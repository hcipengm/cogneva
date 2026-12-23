//! Collaboration 自有配置段（pge / boundary）——core
//! config.rs 不聚合单 crate 配置。自读 cogneva.json
//! 对应段，无 env 映射的段保持 JSON 驱动。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

use cog_core::{SFError, SFResult};

fn load_section<T: serde::de::DeserializeOwned + Default>(pointer: &str) -> SFResult<T> {
    let path = cog_core::paths::config_file();
    load_section_from(Path::new(&path), pointer)
}

fn load_section_from<T: serde::de::DeserializeOwned + Default>(
    path: &Path,
    pointer: &str,
) -> SFResult<T> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let root: serde_json::Value = serde_json::from_str(&text)
                .map_err(|e| SFError::Config(format!("{}: {e}", path.display())))?;
            match root.pointer(pointer) {
                Some(section) => serde_json::from_value(section.clone())
                    .map_err(|e| SFError::Config(format!("{} {pointer}: {e}", path.display()))),
                None => Ok(T::default()),
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(SFError::Config(format!("{}: {e}", path.display()))),
    }
}

/// Self-review quality gate configuration for PGE actors.
///
/// The switch is the ablation knob: `enabled=false` (the default) skips every
/// self-review call so a deployment can compare outcomes with it on and off.
/// When enabled, planner, generator and evaluator outputs go through the one
/// [`cog_core::SelfReviewConfig`] loop.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SelfReviewSettings {
    /// Ablation switch. Default off: existing deployments keep their behaviour
    /// until the experiment turns it on.
    pub enabled: bool,
    pub quality_threshold: f32,
    /// Whether a verdict below the threshold buys a rewrite of the output.
    /// `false` keeps the critique and the comparison and drops the rewrite:
    /// the gap list goes back with the actor's own output, and the actor's
    /// normal retry path is what produces the next attempt.
    pub revise: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec: Option<String>,
    pub best_practices: Vec<String>,
}

impl Default for SelfReviewSettings {
    fn default() -> Self {
        // 这两条判据在 `cog_core::types::self_review::SelfReviewConfig` 里有唯一
        // 一份声明（生产装配从交付配置读的就是那一份）。
        let core = cog_core::types::self_review::SelfReviewConfig::default();
        Self {
            enabled: false,
            quality_threshold: core.quality_threshold,
            revise: true,
            spec: None,
            best_practices: Vec::new(),
        }
    }
}

impl SelfReviewSettings {
    pub fn load() -> SFResult<Self> {
        load_section("/self_review")
    }

    pub fn load_from(path: &Path) -> SFResult<Self> {
        load_section_from(path, "/self_review")
    }

    /// Convert to the runtime [`cog_core::SelfReviewConfig`] when enabled.
    pub fn to_config(&self) -> Option<cog_core::SelfReviewConfig> {
        if !self.enabled {
            return None;
        }
        Some(cog_core::SelfReviewConfig {
            quality_threshold: self.quality_threshold,
            revise: self.revise,
            spec: self.spec.clone(),
            best_practices: self.best_practices.clone(),
        })
    }
}

/// PGE pipeline configuration: optional JSON Schemas constraining actor
/// outputs, plus the local-repair budget.
///
/// When a schema is configured for an actor (keyed by actor name:
/// "planner", "generator", "evaluator", "moderator", "merger"), the actor
/// injects it into the prompt context as `output_schema` and validates the
/// raw LLM output against it. Validation failures are logged and the legacy
/// lenient parsing still applies, so a bad schema can never break the
/// pipeline.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PgeSettings {
    pub schemas: HashMap<String, serde_json::Value>,
    /// Local-repair budget: how many times, after the evaluator judges a
    /// generation a failure, its feedback is handed back to the generator
    /// with the plan held fixed. Only when this runs out does the run
    /// escalate to a global reset, which re-runs the planner. Zero turns the
    /// path off, and then every failure pays for a fresh plan even when the
    /// failure lies in a generation the plan already described.
    #[serde(skip_serializing_if = "is_the_default_local_repair_max")]
    pub local_repair_max: u32,
}

/// The repair budget a run gets when nothing sets one. Two, not one and not
/// unbounded: the first repair is what lets feedback be acted on at all, and
/// the second absorbs a first rewrite that is itself rejected. Past that the
/// feedback is unchanged between iterations, so repeating it cannot buy a
/// different outcome — either the plan is the real defect, which is the global
/// reset's job, or nothing in the feedback is actionable.
// cap: fixed — 再来一次得不到不同的结局：要么计划本身就是缺陷（那是全局重置的事），要么反馈里没有可执行的东西
// keep: 删掉后同一个结局被一遍遍重来，反馈里没有可执行的东西也还在修；由「再来一次得不到不同的结局」兜住
pub const DEFAULT_LOCAL_REPAIR_MAX: u32 = 2;

/// A zero here would close the repair loop for every deployment that does not
/// set one, which is the state this constant exists to leave behind, so it is
/// refused where it is written rather than in a test.
const _: () = assert!(DEFAULT_LOCAL_REPAIR_MAX > 0);

impl Default for PgeSettings {
    fn default() -> Self {
        Self {
            schemas: HashMap::new(),

            local_repair_max: DEFAULT_LOCAL_REPAIR_MAX,
        }
    }
}

impl PgeSettings {
    pub fn load() -> SFResult<Self> {
        load_section("/pge")
    }

    pub fn load_from(path: &Path) -> SFResult<Self> {
        load_section_from(path, "/pge")
    }

    /// 这个席位交什么形状的产物。
    ///
    /// 键是**席位**——协议里按名字寻址的那一格，不是坐上去的人的标签：同一个席位
    /// 换个人坐，拿到的是同一份 schema。调用方传的是 `cog_core::roles` 里的席位常量，
    /// 不是某个 agent 的名字；这里把参数就叫 `seat`，免得下一个读代码的人以为它可以
    /// 收一个人的标签。
    pub fn schema_for(&self, seat: &str) -> Option<serde_json::Value> {
        self.schemas.get(seat).cloned()
    }
}

/// Ralph Loop 的停滞窗口配置。**没有迭代预算**：轮数不是「停」的理由，
/// 停的理由只有一个——终态到了；停滞是诊断的触发，不是结束。
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct RalphSettings {
    /// 停滞窗口：最近这么多轮不买进展即终止——归一化反馈逐字相同（同一失败
    /// 原样重放），或分数未升且产物未增长的改写重放（读数不足两个不下结论）。
    /// 这个值同时决定归档历史保留的尾部长度。0 = 关闭停滞检测。
    #[serde(skip_serializing_if = "is_the_default_ralph_window")]
    pub stagnation_window: u32,
}

impl Default for RalphSettings {
    fn default() -> Self {
        // 停滞窗由循环自己声明（`RalphLoopConfig`）：两处各写一份，改一处忘一处
        // 的那天，配置说五轮、循环说别的。
        let loop_defaults = crate::squad::ralph::ralph_loop::RalphLoopConfig::default();
        Self {
            stagnation_window: loop_defaults.stagnation_window,
        }
    }
}

impl RalphSettings {
    pub fn load() -> SFResult<Self> {
        load_section("/ralph")
    }

    pub fn load_from(path: &Path) -> SFResult<Self> {
        load_section_from(path, "/ralph")
    }

    /// Convert to the loop-level config struct.
    pub fn to_loop_config(&self) -> crate::squad::ralph::RalphLoopConfig {
        crate::squad::ralph::RalphLoopConfig {
            stagnation_window: self.stagnation_window,
        }
    }
}

/// Boundary rule configuration（cog-collaboration 注入 Evaluator 做动态
/// 边界维度评估）。规则元素类型 [`cog_core::BoundaryRule`] 是跨 crate
/// 数据契约，留在 core。
#[derive(Debug, Clone, Serialize, Deserialize, Default, schemars::JsonSchema)]
pub struct BoundaryConfig {
    #[serde(default)]
    pub rules: Vec<cog_core::BoundaryRule>,
}

impl BoundaryConfig {
    pub fn load() -> SFResult<Self> {
        load_section("/boundary")
    }

    pub fn load_from(path: &Path) -> SFResult<Self> {
        load_section_from(path, "/boundary")
    }
}

// 等于代码默认值的旋钮不出现在序列化里：模板不必抄一遍，部署真要改它时写进去
// 仍然生效。`defaults()` 读的就是这条路径，所以「类型还产不产生这一格」和
// 「模板该不该写它」是同一个答案。
fn is_the_default_local_repair_max(v: &u32) -> bool {
    *v == DEFAULT_LOCAL_REPAIR_MAX
}

fn is_the_default_ralph_window(v: &u32) -> bool {
    *v == RalphSettings::default().stagnation_window
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkout::{rendered_root, repo_root};

    #[test]
    fn boundary_config_default_has_no_rules() {
        assert!(BoundaryConfig::default().rules.is_empty());
    }

    #[test]
    fn missing_file_returns_defaults() {
        let p = Path::new("/nonexistent/cogneva.json");
        assert!(PgeSettings::load_from(p).unwrap().schemas.is_empty());
        assert!(BoundaryConfig::load_from(p).unwrap().rules.is_empty());
    }

    #[test]
    fn a_pge_section_without_the_repair_budget_gets_the_policy_default() {
        let dir = std::env::temp_dir().join(format!("cog-collab-pge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cogneva.json");
        // The shipped deployments write the `pge` section for its schemas, so a
        // budget that is absent there must still leave the repair loop open:
        // reading a missing key as 0 is what made the loop unreachable.
        std::fs::write(&path, r#"{"pge": {"schemas": {}}}"#).unwrap();
        assert_eq!(
            PgeSettings::load_from(&path).unwrap().local_repair_max,
            DEFAULT_LOCAL_REPAIR_MAX
        );
        // An explicit 0 still means off — the default fills absences, it does
        // not overrule the deployment.
        std::fs::write(&path, r#"{"pge": {"local_repair_max": 0}}"#).unwrap();
        assert_eq!(PgeSettings::load_from(&path).unwrap().local_repair_max, 0);
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }

    /// A configuration section this crate reads: the pointer a template has to
    /// write it under, and the type that decides what the section may contain.
    struct Section {
        pointer: &'static str,
        /// Read a copy back through the type and serialize it again. The
        /// comparison is against *that* rather than against a field list
        /// written here, so a field added to the type joins the check without
        /// anyone remembering to write it down twice.
        read_back: fn(&serde_json::Value) -> serde_json::Value,
    }

    impl Section {
        fn of<T>(pointer: &'static str) -> Self
        where
            T: serde::de::DeserializeOwned + serde::Serialize + Default,
        {
            Self {
                pointer,
                read_back: |value| {
                    let typed: T = serde_json::from_value(value.clone())
                        .unwrap_or_else(|e| panic!("a section does not fit its type: {e}"));
                    serde_json::to_value(typed).expect("a section read back serializes")
                },
            }
        }

        fn name(&self) -> &'static str {
            self.pointer.trim_start_matches('/')
        }

        /// Whether the type demonstrably has a field at `key`, proved by
        /// handing it a value and reading it back.
        ///
        /// Needed because a section may write an optional key as `null`, and a
        /// null is dropped on the way back out exactly like a key that no field
        /// stands behind — so the round trip alone cannot tell an unset knob
        /// from a typo'd one. A probe value can: a real field keeps it, an
        /// unknown key drops every one of them.
        fn has_field(
            &self,
            section: &serde_json::Map<String, serde_json::Value>,
            key: &str,
        ) -> bool {
            let probes = [
                serde_json::json!("probe"),
                serde_json::json!(1),
                serde_json::json!(true),
                serde_json::json!([]),
                serde_json::json!({}),
            ];
            probes.iter().any(|probe| {
                let mut probed = section.clone();
                probed.insert(key.to_string(), probe.clone());
                let read_back = (self.read_back)(&serde_json::Value::Object(probed));
                read_back.get(key).is_some()
            })
        }
    }

    /// Every section this crate reads.
    fn sections() -> Vec<Section> {
        vec![
            Section::of::<BoundaryConfig>("/boundary"),
            Section::of::<PgeSettings>("/pge"),
            Section::of::<RalphSettings>("/ralph"),
            Section::of::<SelfReviewSettings>("/self_review"),
        ]
    }

    /// The pointers the loader can actually be asked for, read out of this
    /// crate's source instead of listed here a second time.
    ///
    /// This function is the point of the gate. `ralph` was read by the code and
    /// written by no template, and nothing compared the two — so the list of
    /// things to compare cannot be another hand-written list, which would let
    /// the next section escape the same way.
    fn pointers_the_loader_can_be_asked_for() -> Vec<String> {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut out = Vec::new();
        let mut dirs = vec![src];
        while let Some(dir) = dirs.pop() {
            for entry in
                std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
            {
                let path = entry.expect("readable dir entry").path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path)
                    .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
                for line in text.lines() {
                    let call = line.trim_start();
                    let args = call
                        .strip_prefix("load_section_from(")
                        .or_else(|| call.strip_prefix("load_section("));
                    let Some(args) = args else { continue };
                    // Both call shapes put the pointer in the first quoted
                    // string: the plain one takes it as its only argument, the
                    // `_from` one as its second, after the path.
                    if let Some(pointer) = args.split('"').nth(1) {
                        out.push(pointer.to_string());
                    }
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// The config a deployment ships, wherever it is embedded.
    ///
    /// Two places embed it: the root config file and the rendered profiles.
    /// They have to agree, so the comparison is over all of them rather than
    /// over the one that happens to be edited.
    fn shipped_configs(root: &Path) -> Vec<(String, serde_json::Value)> {
        let mut out = Vec::new();
        out.push((
            "config/cogneva.json".to_string(),
            read_config(&root.join("config/cogneva.json")),
        ));
        let rendered = rendered_root();
        let mut profiles: Vec<_> = std::fs::read_dir(&rendered)
            .unwrap_or_else(|e| panic!("read {}: {e}", rendered.display()))
            .map(|e| e.expect("readable dir entry").path())
            .filter(|p| p.is_dir())
            .collect();
        profiles.sort();
        for dir in profiles {
            let file = dir.join("10-configmap-cogneva-json.yaml");
            out.push((file.display().to_string(), read_config(&file)));
        }
        out
    }

    /// Read the config wherever it is shipped: the chart keeps it as a file of
    /// its own, a ConfigMap manifest keeps it as a block scalar.
    fn read_config(path: &Path) -> serde_json::Value {
        match path.extension().and_then(|e| e.to_str()) {
            Some("json") => read_json(path),
            Some("yaml") => read_config_manifest(path),
            other => panic!("{} has no known config format ({other:?})", path.display()),
        }
    }

    fn read_json(path: &Path) -> serde_json::Value {
        let raw = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        serde_json::from_str(&raw)
            .unwrap_or_else(|e| panic!("{} is not valid JSON: {e}", path.display()))
    }

    /// Pull the config back out of a ConfigMap manifest.
    ///
    /// The payload is a YAML block scalar indented under its key, so it is
    /// de-indented and parsed as the JSON it is. A manifest that stops carrying
    /// the key, or carries it empty, fails here rather than passing quietly.
    fn read_config_manifest(path: &Path) -> serde_json::Value {
        let raw = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let lines: Vec<&str> = raw.lines().collect();
        let start = lines
            .iter()
            .position(|l| l.starts_with("  ") && l.trim_start().starts_with("cogneva.json: |"))
            .unwrap_or_else(|| panic!("{} embeds no cogneva.json block", path.display()));
        let mut payload = String::new();
        for line in &lines[start + 1..] {
            match line.strip_prefix("    ") {
                Some(rest) => {
                    payload.push_str(rest);
                    payload.push('\n');
                }
                None if line.trim().is_empty() => payload.push('\n'),
                None => break,
            }
        }
        serde_json::from_str(&payload)
            .unwrap_or_else(|e| panic!("{} embeds an unparseable config: {e}", path.display()))
    }

    /// Every section the loader can be asked for is declared, and every
    /// declared section is asked for somewhere. A new section read by the code
    /// but missing from `sections()` would go unchecked, which is the state
    /// `ralph` was in.
    #[test]
    fn every_section_the_loader_reads_is_declared() {
        let mut declared: Vec<String> = sections().iter().map(|s| s.pointer.to_string()).collect();
        declared.sort();
        assert_eq!(
            pointers_the_loader_can_be_asked_for(),
            declared,
            "the sections this crate loads and the sections the template check covers disagree"
        );
    }

    /// A shipped template is a claim about each section's type, and both
    /// directions of that claim have to hold.
    ///
    /// serde passes over a key with no field behind it without a word, so an
    /// entry nothing reads looks exactly like one that was applied — that is
    /// the direction a typo hides in. A field read but never written ships a
    /// value the operator can neither see nor change, and a section the code
    /// reads but no template writes is the same defect one level up: the knob
    /// is invisible, and only its built-in default can apply.
    fn assert_sections_match(file: &str, doc: &serde_json::Value) {
        for section in sections() {
            let name = section.name();
            let value = doc.get(name).unwrap_or_else(|| {
                panic!(
                    "{file} writes no `{name}` section, which the code reads: every \
                     deployment silently takes the built-in default"
                )
            });
            let object = value
                .as_object()
                .unwrap_or_else(|| panic!("{file} `{name}` is not an object"));
            let written: Vec<&String> = object.keys().filter(|k| !k.starts_with('_')).collect();

            // 反方向（类型产出的每个键都要写进模板）已经不成立，也不再要求：
            // 交付模板不再抄一遍代码里已有的默认值（D1），没写的那个键由 serde
            // 默认值回答，操作员照样可以在部署里写它——只是模板不再替他写出来。
            // 仍然会红的是另一个方向：模板写下的键必须有人读（下面那段）。

            // Every key the template writes has to be one the type knows. The
            // round trip answers it for anything with a value in it; a key
            // sitting at `null` is dropped either way, so it is decided by
            // probing instead.
            let read_back = (section.read_back)(value);
            let read_back_keys = read_back
                .as_object()
                .expect("a section read back is an object");
            for key in &written {
                if read_back_keys.contains_key(*key) || section.has_field(object, key) {
                    continue;
                }
                panic!(
                    "{file} `{name}.{key}` has no field behind it: serde passes it \
                     over in silence, so it reads as applied while nothing uses it"
                );
            }
        }
    }

    #[test]
    fn shipped_config_templates_track_every_section_surface() {
        let root = repo_root();
        let mut seen = 0;
        for (file, doc) in shipped_configs(&root) {
            assert_sections_match(&file, &doc);
            seen += 1;
        }
        assert!(seen >= 4, "only {seen} shipped configs were found");
    }

    /// The three embedders of the config ship one and the same document. The
    /// rendered profiles and the static manifest are separate files from the
    /// chart's, and only the chart's is edited by hand, so a change that misses
    /// one of them would otherwise reach the cluster as two different configs
    /// with no reading saying which one a pod got.
    #[test]
    fn the_embedders_ship_one_and_the_same_config() {
        let root = repo_root();
        let mut configs = shipped_configs(&root).into_iter();
        let (reference_file, reference) = configs.next().expect("a chart source config");
        let reference = without_projected_leaves(reference);
        for (file, doc) in configs {
            assert_eq!(
                without_projected_leaves(doc),
                reference,
                "{file} ships a different config than {reference_file}"
            );
        }
    }

    /// 把**按部署形态投影**的那几个叶子抹平，再比其余部分。
    ///
    /// chart 的源文件里 `system.sandbox_executor_url` 是一条服务地址，渲染之后是每副
    /// 副本一条的地址表——这是同一个键在两个阶段的两个形状，不是两份不一致的配置。
    /// 投影本身由渲染链与 parity 门判（`sync-static-manifests.sh --check` 逐字节比对
    /// 静态清单与渲染产物），这条测试判的是**别的键**有没有在某个载体里被漏掉或改掉。
    /// 不认这条差，每次改投影都会把这条测试判红，而红的原因与它要防的事无关。
    fn without_projected_leaves(mut doc: serde_json::Value) -> serde_json::Value {
        const PROJECTED: [&str; 1] = ["sandbox_executor_url"];
        fn walk(value: &mut serde_json::Value, projected: &[&str]) {
            match value {
                serde_json::Value::Object(map) => {
                    for (key, child) in map.iter_mut() {
                        if projected.contains(&key.as_str()) {
                            *child = serde_json::Value::String("<projected>".to_string());
                        } else {
                            walk(child, projected);
                        }
                    }
                }
                serde_json::Value::Array(items) => {
                    for item in items.iter_mut() {
                        walk(item, projected);
                    }
                }
                _ => {}
            }
        }
        walk(&mut doc, &PROJECTED);
        doc
    }

    #[test]
    fn ralph_settings_defaults_carry_the_window_and_no_budget() {
        let p = Path::new("/nonexistent/cogneva.json");
        let r = RalphSettings::load_from(p).unwrap();
        // 默认窗口由实测导出（没有样本时是 0）：写死一个轮数就是人拍的界。
        assert_eq!(r.stagnation_window, crate::stagnation::window_rounds());
        // 预算已经不存在：配置文件里再写 `ralph.max_iterations` 也不该有字段接它，
        // 那一条由「每个配置键都被一份交付文档点名」那一族门负责。
    }

    /// 自检的消融开关：缺省关闭，只有配置把它打开时才产出 SelfReviewConfig；
    /// revise 这类旋钮要原样传进 SelfReviewLoop 读的那份配置。
    #[test]
    fn the_self_review_switch_defaults_off_and_carries_the_loop_config_when_on() {
        let missing = Path::new("/nonexistent/cogneva.json");
        let default = SelfReviewSettings::load_from(missing).unwrap();
        assert!(!default.enabled, "消融开关默认必须是关的");
        assert!(default.to_config().is_none(), "关闭时不得买任何自检调用");

        let dir =
            std::env::temp_dir().join(format!("cog-collab-self-review-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cogneva.json");
        std::fs::write(
            &path,
            r#"{"self_review": {"enabled": true, "revise": false}}"#,
        )
        .unwrap();
        let on = SelfReviewSettings::load_from(&path).unwrap();
        assert!(on.enabled);
        let cfg = on.to_config().expect("打开时应当产出循环配置");
        assert!(!cfg.revise, "只判不写的旋钮要传进统一自检循环");

        std::fs::write(&path, r#"{"self_review": {"enabled": false}}"#).unwrap();
        assert!(
            SelfReviewSettings::load_from(&path)
                .unwrap()
                .to_config()
                .is_none(),
            "默认关闭的部署即使整段都在也不得调用自检"
        );
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }

    /// 交付的配置文件里这个消融开关必须是关的：开关随时能打开做实验，
    /// 但默认部署不能悄悄开始买自检调用。
    #[test]
    fn the_shipped_config_ships_the_self_review_switch_off() {
        let path = repo_root().join("config/cogneva.json");
        let text =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let doc: serde_json::Value = serde_json::from_str(&text).expect("valid config json");
        assert_eq!(
            doc.get("self_review").and_then(|v| v.get("enabled")),
            Some(&serde_json::json!(false)),
            "交付配置里的 self_review.enabled 必须存在且为 false"
        );
    }

    #[test]
    fn reads_sections() {
        let dir = std::env::temp_dir().join(format!("cog-collab-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cogneva.json");
        std::fs::write(
            &path,
            r#"{"pge": {"schemas": {"planner": {"type": "object"}}},
                "boundary": {"rules": [{"name": "r1", "rule_type": "soft", "description": "d"}]}}"#,
        )
        .unwrap();
        assert!(PgeSettings::load_from(&path)
            .unwrap()
            .schema_for("planner")
            .is_some());
        assert_eq!(BoundaryConfig::load_from(&path).unwrap().rules.len(), 1);
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }
}
