use std::collections::BTreeMap;

fn identifier_before_paren(statement: &str) -> Option<&str> {
    let head = &statement[..statement.find('(')?];
    let head = head.trim_end();
    let start = head.rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).map_or(0, |index| index + 1);
    let name = &head[start..];
    (!name.is_empty()).then_some(name)
}

fn is_version(token: &str) -> bool {
    token.starts_with(|c: char| c.is_ascii_digit()) && token.chars().all(|c| c.is_ascii_digit() || c == '.')
}

pub fn number(version: &str) -> Vec<u32> {
    version.split('.').filter_map(|part| part.parse().ok()).collect()
}

// `@since_tizen @if MOBILE 2.3 @elseif WEARABLE 2.3.1 @endif` names no TV version, so take the earliest.
fn version_of(comment: &str) -> Option<&str> {
    let rest = &comment[comment.find("@since_tizen")? + "@since_tizen".len()..];
    let mut tokens = rest.split_whitespace();
    let first = tokens.next()?;
    if first != "@if" {
        return is_version(first).then_some(first);
    }
    tokens.take_while(|token| *token != "@endif").filter(|token| is_version(token)).min_by_key(|token| number(token))
}

fn privlevel(comment: &str) -> Option<String> {
    let rest = &comment[comment.find("@privlevel")? + "@privlevel".len()..];
    rest.split_whitespace().next().map(str::to_string)
}

fn privileges(comment: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in comment.split("@privilege").skip(1) {
        for token in part.split_whitespace() {
            let token = token.trim_start_matches('%').trim_end_matches([',', '.']);
            if !token.starts_with("http://tizen.org/privilege/") {
                break;
            }
            if !out.iter().any(|known| known == token) {
                out.push(token.to_string());
            }
        }
    }
    out
}

/// The tags of the doc comment of a function.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Notes {
    pub since: Option<String>,
    pub privlevel: Option<String>,
    pub privileges: Vec<String>,
}

pub fn functions(header_text: &str) -> BTreeMap<String, Notes> {
    let mut map = BTreeMap::new();
    let mut rest = header_text;
    while let Some(start) = rest.find("/**") {
        let after = &rest[start + 3..];
        let Some(end) = after.find("*/") else { break };
        let comment = &after[..end];
        let tail = &after[end + 2..];
        let statement = tail.split(';').next().unwrap_or("");
        if !statement.contains("typedef")
            && !statement.contains('{')
            && !statement.contains("/*")
            && !statement.contains('#')
            && let Some(name) = identifier_before_paren(statement)
        {
            let notes =
                Notes { since: version_of(comment).map(str::to_string), privlevel: privlevel(comment), privileges: privileges(comment) };
            if notes != Notes::default() {
                map.entry(name.to_string()).or_insert(notes);
            }
        }
        rest = tail;
    }
    map
}

#[cfg(test)]
mod tests {
    use super::functions;

    #[test]
    fn a_plain_tag_gives_its_version() {
        let header = "/**\n * @since_tizen 2.4\n */\nint alarm_cancel(int alarm_id);\n";
        assert_eq!(functions(header)["alarm_cancel"].since.as_deref(), Some("2.4"));
    }

    #[test]
    fn a_profile_tag_gives_the_earliest_version() {
        let header = "/**\n * @since_tizen @if MOBILE 2.4 @elseif WEARABLE 2.3.1 @endif\n */\nint f(void (*cb)(int), void *data);\n";
        assert_eq!(functions(header)["f"].since.as_deref(), Some("2.3.1"));
    }

    #[test]
    fn a_group_comment_gives_no_version_to_the_next_function() {
        let header = "/**\n * @since_tizen 2.3\n * @{\n */\n\n/**\n * @brief Gets.\n */\nint g(int *out);\n";
        assert!(!functions(header).contains_key("g"));
    }

    #[test]
    fn a_macro_gives_no_version_to_the_next_function() {
        let header = "/**\n * @since_tizen 3.0\n */\n#define ALARM_X(a) (a)\nint h(int);\n";
        assert!(!functions(header).contains_key("h"));
    }

    #[test]
    fn the_privilege_tags_are_read() {
        let header = "/**\n * @since_tizen 2.3\n * @privlevel platform\n * @privilege %http://tizen.org/privilege/appmanager.kill\n * @privilege http://tizen.org/privilege/packagemanager.info\n */\nint k(void);\n";
        let notes = &functions(header)["k"];
        assert_eq!(notes.privlevel.as_deref(), Some("platform"));
        assert_eq!(notes.privileges, ["http://tizen.org/privilege/appmanager.kill", "http://tizen.org/privilege/packagemanager.info"]);
    }
}
