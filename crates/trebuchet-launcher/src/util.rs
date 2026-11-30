//! Small helpers shared by the modules of the launcher.

/// `Environment.ExpandEnvironmentVariables`: every `%NAME%` whose variable is set is replaced by its value; unknown
/// names and lone percent signs stay as they are.
pub fn expand_environment_variables(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        result.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) => {
                let name = &after[..end];
                match (!name.is_empty()).then(|| std::env::var(name).ok()).flatten() {
                    Some(value) => {
                        result.push_str(&value);
                        rest = &after[end + 1..];
                    }
                    None => {
                        // The closing percent sign may open the next variable.
                        result.push('%');
                        result.push_str(name);
                        rest = &after[end..];
                    }
                }
            }
            None => {
                result.push('%');
                rest = after;
            }
        }
    }
    result.push_str(rest);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_known_variables_only() {
        let home = std::env::var("PATH").unwrap_or_default();
        assert_eq!(expand_environment_variables("%PATH%"), home);
        assert_eq!(expand_environment_variables("a%TREBUCHET_UNKNOWN_X%b"), "a%TREBUCHET_UNKNOWN_X%b");
        assert_eq!(expand_environment_variables("50% of %PATH%"), format!("50% of {home}"));
        assert_eq!(expand_environment_variables("%%"), "%%");
        assert_eq!(expand_environment_variables("100%"), "100%");
    }
}
