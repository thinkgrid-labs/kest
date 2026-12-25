//! `explain <code>`.

use kest_core::{Acceptance, Rule, Severity, policy};
use serde::Serialize;

/// What a rule is about, as printed in JSON.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Explanation {
    code: &'static str,
    rule: &'static str,
    severity: Severity,
    /// Which mechanism may accept a violation.
    accepted_by: Acceptance,
    #[serde(rename = "explanation")]
    why: &'static str,
    remediation: &'static str,
    /// Code that breaks the rule.
    wrong: Option<&'static str>,
    /// The same code written correctly.
    right: Option<&'static str>,
}

/// Explains a rule code, or the rule that a TypeScript code belongs to.
pub(crate) fn explain(code: &str) -> Result<Explanation, String> {
    let upper = code.to_ascii_uppercase();
    let rule = Rule::from_code(&upper)
        .or_else(|| upper.strip_prefix("TS").and_then(|number| number.parse().ok()).map(policy::compiler_rule));
    let rule = rule.ok_or_else(|| {
        let codes: Vec<&str> = Rule::ALL.iter().map(|rule| rule.code()).collect();
        format!("unknown code `{code}`; use a TypeScript code or one of {}", codes.join(", "))
    })?;
    let (wrong, right) = rule.example().unzip();
    Ok(Explanation {
        code: rule.code(),
        rule: rule.name(),
        severity: rule.severity(),
        accepted_by: rule.acceptance(),
        why: rule.explanation(),
        remediation: rule.remediation(),
        wrong,
        right,
    })
}

impl Explanation {
    pub(crate) fn to_human(&self) -> String {
        let accepted_by = match self.accepted_by {
            Acceptance::Never => "Violations cannot be accepted. They have to be fixed.",
            Acceptance::BaselineOnly => "Only a migration baseline can accept a violation, for a limited time.",
            Acceptance::Exception => {
                "An approved entry in `strict-exceptions.json` or a migration baseline can accept a violation, for a \
                 limited time."
            }
        };
        let mut parts = vec![format!("{} {}", self.code, self.rule), self.why.to_owned(), self.remediation.to_owned()];
        for (title, code) in [("Wrong", self.wrong), ("Right", self.right)] {
            parts.extend(code.map(|code| format!("{title}:\n\n    {}", code.replace('\n', "\n    "))));
        }
        parts.push(accepted_by.to_owned());
        parts.join("\n\n") + "\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_rule_and_compiler_code_is_explained() {
        for rule in Rule::ALL {
            assert!(explain(rule.code()).is_ok_and(|text| text.to_human().contains(rule.remediation())));
        }
        assert_eq!(explain("ts18048").map(|text| text.code), Ok("NUL001"));
        assert_eq!(explain("TS2322").map(|text| text.code), Ok("TSC001"));
        assert!(explain("TS").is_err() && explain("nope").is_err());
    }
}
