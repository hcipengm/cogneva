//! The export face (A45 shape C).
//!
//! The renderer is the single source: a delivery asks for an export, and the
//! delivery engine consumes exactly that export. Two formats are defined:
//!
//! - [`ExportFormat::Yaml`] is the delivery stream — one multi-document YAML,
//!   the same value [`super::render_yaml`] produces, for the apply path.
//! - [`ExportFormat::HelmChart`] is a standard chart generated in memory from
//!   the same object set: `Chart.yaml` plus one `templates/manifests.yaml`
//!   carrying every document. Helm consumes it as the delivery engine; the
//!   chart is never a source checked into the repository.
//!
//! Both formats call [`super::render`] once, so the apply stream and the chart
//! cannot describe different objects.

use super::{render, render_yaml, Inputs, RenderError};

/// The two public faces the delivery path may ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    /// One multi-document YAML stream for `kubectl apply --server-side -f -`.
    Yaml,
    /// A generated Helm chart (metadata + one template file with every object).
    HelmChart,
}

impl ExportFormat {
    /// Parse the CLI spelling. Kept beside the enum so the command and the
    /// format list cannot drift.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "yaml" => Some(Self::Yaml),
            "helm-chart" => Some(Self::HelmChart),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Yaml => "yaml",
            Self::HelmChart => "helm-chart",
        }
    }
}

/// One generated chart file. The path is relative to the chart root and uses
/// `/` so a caller can write it on any host without translating separators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChartFile {
    pub path: String,
    pub contents: String,
}

/// The export value handed to the delivery engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Export {
    /// The apply stream, exactly [`render_yaml`]'s output.
    Yaml(String),
    /// A generated chart, sorted by path. Empty files are never emitted.
    HelmChart(Vec<ChartFile>),
}

impl Export {
    /// Every file the export carries, in path order. The YAML face is one
    /// virtual file so a caller can treat both faces uniformly.
    pub fn files(&self) -> Vec<ChartFile> {
        match self {
            Self::Yaml(stream) => vec![ChartFile {
                path: "manifests.yaml".into(),
                contents: stream.clone(),
            }],
            Self::HelmChart(files) => files.clone(),
        }
    }
}

/// The chart's fixed metadata. `version` is the chart format's required field;
/// it names the generated export, not a release reading, so it is a named
/// fixed convention rather than a value read from the environment.
const CHART_API_VERSION: &str = "v2";
const CHART_NAME: &str = "cogneva";
const CHART_VERSION: &str = "0.0.0+render";

/// 一个**数据型**对象：内容是自由文本（prompt 本子、配置文档），可能带
/// `{{ skill_json }}` 这种运行时占位符——它们是数据，不是模板动作。
///
/// 它不能走 `templates/`：Helm 会解析那里的一切 `{{`，导出门也要求模板里没有
/// 动作。所以它逐字节落在 chart 的 `files/` 下（Helm 不解析 `files/`），由一条
/// 通用模板用 `.Files.Get` 原样发出去。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataManifest {
    /// 对象在 chart 里的文件名（不含目录与扩展名），如 `cogneva-prompts`。
    pub name: String,
    /// 完整的对象 YAML，逐字节原样。
    pub contents: String,
}

/// Render one export face from the same object set [`render`] constructs.
pub fn render_export(inputs: &Inputs, format: ExportFormat) -> Result<Export, RenderError> {
    render_export_with_data(inputs, format, &[])
}

/// Render one export face, carrying the data objects the renderer hands over.
///
/// The apply stream keeps the data objects inline (kubectl does not template);
/// the generated chart carries each one under `files/` byte-identically and
/// points at it from one generic template. The value objects stay in
/// `templates/manifests.yaml`; a data object never appears there.
pub fn render_export_with_data(
    inputs: &Inputs,
    format: ExportFormat,
    data: &[DataManifest],
) -> Result<Export, RenderError> {
    match format {
        ExportFormat::Yaml => {
            let mut stream = render_yaml(inputs)?;
            for item in data {
                if !stream.ends_with('\n') {
                    stream.push('\n');
                }
                stream.push_str("---\n");
                stream.push_str(&item.contents);
            }
            Ok(Export::Yaml(stream))
        }
        ExportFormat::HelmChart => {
            let docs = render(inputs)?;
            let manifest = docs
                .iter()
                .map(serde_yaml::to_string)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| RenderError::Export(error.to_string()))?
                .join("---\n");
            let chart = format!(
                "apiVersion: {CHART_API_VERSION}\nname: {CHART_NAME}\ntype: application\nversion: {CHART_VERSION}\n"
            );
            let mut files = vec![
                ChartFile {
                    path: "Chart.yaml".into(),
                    contents: chart,
                },
                ChartFile {
                    path: "templates/manifests.yaml".into(),
                    contents: manifest,
                },
            ];
            if !data.is_empty() {
                let mut carrier = String::new();
                for item in data {
                    if item.name.is_empty()
                        || item.name == "."
                        || item.name == ".."
                        || item.name.contains('/')
                        || item.name.contains('\\')
                        || item.name.contains('\0')
                    {
                        return Err(RenderError::Export(format!(
                            "data manifest name is not a safe file stem: {:?}",
                            item.name
                        )));
                    }
                    files.push(ChartFile {
                        path: format!("files/{}.yaml", item.name),
                        contents: item.contents.clone(),
                    });
                    carrier.push_str(&format!(
                        "{{{{ .Files.Get \"files/{}.yaml\" }}}}\n",
                        item.name
                    ));
                }
                files.push(ChartFile {
                    path: "templates/data-manifests.yaml".into(),
                    contents: carrier,
                });
            }
            files.sort_by(|a, b| a.path.cmp(&b.path));
            Ok(Export::HelmChart(files))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Profile;

    fn inputs() -> Inputs {
        Inputs {
            namespace: "cogneva".into(),
            profile: Profile::Multi,
            ready_servers: 2,
            image: "localhost:30500/cogneva:rev-42".into(),
            secrets_create: false,
            gateway_max_replicas: 2,
            security_gateway_max_replicas: 2,
            limit_range: crate::render::fixture_limit_range(),
            workload_resources: crate::render::fixture_workload_resources(),
            topology: Default::default(),
            config: crate::render::fixture_config(),
            raw: false,
        }
    }

    fn yaml_docs(stream: &str) -> Vec<serde_json::Value> {
        stream
            .split("---\n")
            .filter(|doc| !doc.trim().is_empty())
            .map(|doc| serde_yaml::from_str(doc).expect("rendered YAML parses"))
            .collect()
    }

    #[test]
    fn format_parser_names_both_faces() {
        assert_eq!(ExportFormat::parse("yaml"), Some(ExportFormat::Yaml));
        assert_eq!(
            ExportFormat::parse("helm-chart"),
            Some(ExportFormat::HelmChart)
        );
        assert_eq!(ExportFormat::parse("chart"), None);
        assert_eq!(ExportFormat::Yaml.as_str(), "yaml");
        assert_eq!(ExportFormat::HelmChart.as_str(), "helm-chart");
    }

    #[test]
    fn the_yaml_export_is_the_delivery_stream() {
        let inputs = inputs();
        let Export::Yaml(exported) = render_export(&inputs, ExportFormat::Yaml).expect("export")
        else {
            panic!("yaml format must return the stream");
        };
        assert_eq!(exported, render_yaml(&inputs).expect("render"));
    }

    #[test]
    fn the_helm_chart_carries_exactly_the_rendered_objects() {
        let inputs = inputs();
        let Export::HelmChart(files) =
            render_export(&inputs, ExportFormat::HelmChart).expect("export")
        else {
            panic!("helm chart format must return files");
        };
        let paths: Vec<_> = files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["Chart.yaml", "templates/manifests.yaml"]);

        let chart = files
            .iter()
            .find(|file| file.path == "Chart.yaml")
            .expect("chart metadata");
        assert!(chart.contents.contains("apiVersion: v2"));
        assert!(chart.contents.contains("name: cogneva"));

        let template = files
            .iter()
            .find(|file| file.path == "templates/manifests.yaml")
            .expect("manifest template");
        let exported = yaml_docs(&template.contents);
        let rendered = render(&inputs).expect("render");
        assert_eq!(exported, rendered, "the chart must carry the same objects");
    }

    #[test]
    fn a_data_manifest_with_a_path_is_refused() {
        let bad = DataManifest {
            name: "../escape".into(),
            contents: "x".into(),
        };
        let error = render_export_with_data(&inputs(), ExportFormat::HelmChart, &[bad])
            .expect_err("path traversal must be refused");
        assert!(format!("{error}").contains("safe file stem"));
    }

    #[test]
    fn a_data_object_keeps_its_braces_and_ships_through_files() {
        let data = vec![DataManifest {
            name: "cogneva-prompts".into(),
            contents: "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: cogneva-prompts\ndata:\n  default.yaml: |\n    {{ skill_json }}\n".into(),
        }];
        let Export::HelmChart(files) =
            render_export_with_data(&inputs(), ExportFormat::HelmChart, &data).expect("export")
        else {
            panic!("helm chart format must return files")
        };
        let carrier = files
            .iter()
            .find(|file| file.path == "files/cogneva-prompts.yaml")
            .expect("the data file must be carried verbatim");
        assert_eq!(
            carrier.contents, data[0].contents,
            "data must be byte-identical"
        );
        let template = files
            .iter()
            .find(|file| file.path == "templates/data-manifests.yaml")
            .expect("the generic carrier template");
        assert_eq!(
            template.contents, "{{ .Files.Get \"files/cogneva-prompts.yaml\" }}\n",
            "the template must only point at the data file"
        );
        let manifest = files
            .iter()
            .find(|file| file.path == "templates/manifests.yaml")
            .expect("value manifest");
        assert!(
            !manifest.contents.contains("skill_json"),
            "a data object must not be inlined into the templated manifest"
        );
    }

    #[test]
    fn the_apply_stream_keeps_data_objects_inline() {
        let data = vec![DataManifest {
            name: "cogneva-prompts".into(),
            contents: "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: cogneva-prompts\ndata:\n  default.yaml: |\n    {{ skill_json }}\n".into(),
        }];
        let Export::Yaml(stream) =
            render_export_with_data(&inputs(), ExportFormat::Yaml, &data).expect("export")
        else {
            panic!("yaml format must return the stream")
        };
        assert!(stream.contains("{{ skill_json }}"));
        assert!(stream.contains("name: cogneva-prompts"));
    }

    #[test]
    fn the_export_carries_no_secret_values() {
        let inputs = inputs();
        for format in [ExportFormat::Yaml, ExportFormat::HelmChart] {
            let export = render_export(&inputs, format).expect("export");
            for file in export.files() {
                assert!(
                    !file.contents.contains("kind: Secret"),
                    "{} must not carry a Secret object",
                    file.path
                );
                // A `password:` line is a leak unless its value is a
                // placeholder the pod substitutes from the credentials
                // Secret (`__SUPERUSER__`); the Patroni document is built
                // that way on purpose.
                for line in file.contents.lines() {
                    if let Some((_, value)) = line.split_once("password:") {
                        let value = value.trim().trim_matches(|c| c == '"' || c == '\'');
                        assert!(
                            value.starts_with("__") && value.ends_with("__"),
                            "{} carries a password value: {line}",
                            file.path
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_helm_export_is_a_template_not_a_modelled_value() {
        let export = render_export(&inputs(), ExportFormat::HelmChart).expect("export");
        for file in export.files() {
            assert!(
                !file.contents.contains("{{"),
                "{} must not contain Helm template actions",
                file.path
            );
        }
    }
}
