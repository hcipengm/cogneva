//! External evaluation-flow declarations (config only).
//!
//! The host buildah evaluation arm is gone: trusted cases run in the sandbox
//! executor cage and untrusted/heterogeneous cases run as platform-created
//! Jobs. This module keeps only the declaration parser for foreign flows that
//! the table runner schedules on those platform execution faces.

use cog_eval::ExecLimits;

/// 外部流派的声明：一行一支，制表符分三段——`名字 <TAB> 列名,列名 <TAB> 在这道题里怎么起它`。
pub const ENV_FOREIGN_FLOWS: &str = "COGNEVA_EVAL_FOREIGN_FLOWS";
/// 一支外部流派跑一次的上限：核数、内存。一起给，缺一条整条声明不成立。
pub const ENV_FOREIGN_CPUS: &str = "COGNEVA_EVAL_FOREIGN_CPUS";
pub const ENV_FOREIGN_MEMORY_MB: &str = "COGNEVA_EVAL_FOREIGN_MEMORY_MB";

/// 一支外部流派的声明：谁、落在哪几列上、怎么起它、上限多少。
#[derive(Debug, Clone)]
pub struct ForeignFlowSpec {
    pub name: String,
    /// 它在哪些列上有定义（基准名）。列外的地方这一行**不建格子**，不是零分。
    pub columns: Vec<String>,
    pub entrypoint: String,
    pub limits: ExecLimits,
}

/// 环境里声明的、可用的外部流派声明。
///
/// 读不出来就是 `Err(为什么)`，**不是**一个空列表：一块写坏的声明与「这次没有外部流派」
/// 读起来一样，而处置相反——前者要去改声明，后者什么都不用做。
pub fn foreign_flows() -> Result<Vec<ForeignFlowSpec>, String> {
    let raw = match std::env::var(ENV_FOREIGN_FLOWS) {
        Ok(raw) => raw,
        Err(std::env::VarError::NotPresent) => String::new(),
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err(format!("`{ENV_FOREIGN_FLOWS}` is not valid UTF-8"));
        }
    };
    let lines: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    parse_flows(&raw, foreign_limits()?)
}

/// 读一块声明。纯函数：它读的是**文本**，环境那一步在外面——所以「哪种声明算写坏了」
/// 能被单测直接钉住，不必去动进程级的环境变量。
fn parse_flows(raw: &str, limits: ExecLimits) -> Result<Vec<ForeignFlowSpec>, String> {
    let lines: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let mut flows: Vec<ForeignFlowSpec> = Vec::new();
    for line in lines {
        let mut parts = line.split('\t').map(str::trim);
        let (Some(name), Some(columns), Some(entrypoint), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(format!(
                "`{ENV_FOREIGN_FLOWS}` has a line that is not \
                 `name<TAB>column,column<TAB>how to start it`: {line}"
            ));
        };
        if name.is_empty() || entrypoint.is_empty() {
            return Err(format!(
                "`{ENV_FOREIGN_FLOWS}` has a line with no name or no entrypoint: {line}"
            ));
        }
        let columns: Vec<String> = columns
            .split(',')
            .map(str::trim)
            .filter(|column| !column.is_empty())
            .map(String::from)
            .collect();
        if columns.is_empty() {
            return Err(format!(
                "`{ENV_FOREIGN_FLOWS}` declares `{name}` on no column: a row that lands on no \
                 column never runs, and reads like a row that scored zero"
            ));
        }
        if flows.iter().any(|flow| flow.name == name) {
            return Err(format!(
                "`{ENV_FOREIGN_FLOWS}` declares `{name}` twice: two rows with one name cannot be \
                 told apart in the table"
            ));
        }
        let mut unique_columns = std::collections::BTreeSet::new();
        if let Some(duplicate) = columns
            .iter()
            .find(|column| !unique_columns.insert(column.as_str()))
        {
            return Err(format!(
                "`{ENV_FOREIGN_FLOWS}` declares `{name}` on `{duplicate}` twice: one row cannot \
                 occupy the same column twice"
            ));
        }
        flows.push(ForeignFlowSpec {
            name: name.to_string(),
            columns,
            entrypoint: entrypoint.to_string(),
            limits,
        });
    }
    Ok(flows)
}

/// 三条上限。缺一条就整条声明不成立，理由要说得出缺的是哪一条。
fn foreign_limits() -> Result<ExecLimits, String> {
    let number = |key: &str| -> Result<f64, String> {
        std::env::var(key)
            .map_err(|_| {
                format!(
                    "external flows are declared but `{key}` is not set: how much of this \
                     machine a foreign flow may take is the one knob this run can hold on a \
                     loop that is not ours, and this build will not invent it"
                )
            })?
            .trim()
            .parse::<f64>()
            .map_err(|e| format!("`{key}` is not a number ({e})"))
    };
    let cpus = number(ENV_FOREIGN_CPUS)?;
    let memory_mb = number(ENV_FOREIGN_MEMORY_MB)?;
    limits_from_numbers(cpus, memory_mb)
}

// cap: fixed — binary unit conversion from the MiB unit named in
// `COGNEVA_EVAL_FOREIGN_MEMORY_MB` to bytes.
const BYTES_PER_MEBIBYTE: f64 = 1024.0 * 1024.0;

fn limits_from_numbers(cpus: f64, memory_mb: f64) -> Result<ExecLimits, String> {
    if !cpus.is_finite() || !memory_mb.is_finite() || cpus <= 0.0 || memory_mb <= 0.0 {
        return Err("foreign flow limits must be positive finite numbers".into());
    }
    if cpus > f32::MAX as f64 {
        return Err(format!(
            "`{ENV_FOREIGN_CPUS}`={cpus} cannot be represented as an f32 CPU budget"
        ));
    }
    let cpus_f32 = cpus as f32;
    if !cpus_f32.is_finite() || cpus_f32 <= 0.0 {
        return Err(format!(
            "`{ENV_FOREIGN_CPUS}`={cpus} rounds to no usable f32 CPU budget"
        ));
    }
    let memory_bytes = memory_mb * BYTES_PER_MEBIBYTE;
    if !memory_bytes.is_finite() || memory_bytes < 1.0 || memory_bytes >= u64::MAX as f64 {
        return Err(format!(
            "`{ENV_FOREIGN_MEMORY_MB}`={memory_mb} is outside the representable byte budget"
        ));
    }
    Ok(ExecLimits {
        cpus: cpus_f32,
        memory_bytes: memory_bytes as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flows_parse_and_refuse_malformed_lines() {
        let limits = ExecLimits {
            cpus: 2.0,
            memory_bytes: 1024,
        };
        let flows = parse_flows("swe-agent\tswe-bench-pro\tsweagent solve\n", limits).unwrap();
        assert_eq!(flows.len(), 1);
        assert_eq!(flows[0].name, "swe-agent");
        assert_eq!(flows[0].columns, vec!["swe-bench-pro"]);
        let multi = parse_flows(
            "swe-agent\tswe-bench-pro,platform-shell\tsweagent solve\n",
            limits,
        )
        .unwrap();
        assert_eq!(multi[0].columns, vec!["swe-bench-pro", "platform-shell"]);
        let padded = parse_flows(
            "  swe-agent \t swe-bench-pro , platform-shell \t sweagent solve  \n",
            limits,
        )
        .unwrap();
        assert_eq!(padded[0].name, "swe-agent");
        assert_eq!(padded[0].columns, vec!["swe-bench-pro", "platform-shell"]);
        assert_eq!(padded[0].entrypoint, "sweagent solve");
        assert!(parse_flows("bad\tline", limits).is_err());
        assert!(parse_flows("x\tcol\ta\textra", limits).is_err());
        assert!(parse_flows("x\t,\tcmd", limits).is_err());
        assert!(parse_flows("x\tcol\tcmd\nx\tcol\tcmd", limits).is_err());
        assert!(parse_flows("x\tcol,col\tcmd", limits).is_err());
        assert!(parse_flows("# only a comment\n", limits)
            .unwrap()
            .is_empty());
        let parsed = limits_from_numbers(2.0, 1024.0).unwrap();
        assert_eq!(parsed.cpus, 2.0);
        assert_eq!(parsed.memory_bytes, 1024 * 1024 * 1024);
        assert!(limits_from_numbers(f64::INFINITY, 1024.0).is_err());
        assert!(limits_from_numbers(f64::NAN, 1024.0).is_err());
        assert!(limits_from_numbers(2.0, 1e30).is_err());
        assert!(
            limits_from_numbers(2.0, (u64::MAX as f64) / BYTES_PER_MEBIBYTE).is_err(),
            "exactly 2^64 bytes is not a representable u64 budget"
        );
        assert!(limits_from_numbers(1e40, 1024.0).is_err());
        assert!(limits_from_numbers(0.0, 1024.0).is_err());
        assert!(limits_from_numbers(1e-50, 1024.0).is_err());
        assert!(limits_from_numbers(2.0, 1e-10).is_err());
    }
}
