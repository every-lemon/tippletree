use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrontMatter {
    pub scalars: BTreeMap<String, String>,
    pub lists: BTreeMap<String, Vec<String>>,
    pub maps: BTreeMap<String, BTreeMap<String, String>>,
}

impl FrontMatter {
    pub fn scalar(&self, key: &str) -> Option<&str> {
        self.scalars.get(key).map(String::as_str)
    }

    pub fn list(&self, key: &str) -> Option<&[String]> {
        self.lists.get(key).map(Vec::as_slice)
    }

    pub fn map(&self, key: &str) -> Option<&BTreeMap<String, String>> {
        self.maps.get(key)
    }
}

#[derive(Debug, Clone)]
enum Block {
    Empty,
    List(Vec<String>),
    Map(BTreeMap<String, String>),
}

pub fn parse_document(text: &str) -> Result<(FrontMatter, String), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines: Vec<&str> = text.lines().collect();
    if lines.first().map(|line| line.trim()) != Some("---") {
        return Err("missing YAML frontmatter".to_string());
    }
    let end = lines
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, line)| line.trim() == "---")
        .map(|(index, _)| index)
        .ok_or_else(|| "unterminated YAML frontmatter".to_string())?;
    let mut frontmatter = FrontMatter::default();
    let mut blocks: BTreeMap<String, Block> = BTreeMap::new();
    let mut current_key: Option<String> = None;
    for (offset, raw) in lines[1..end].iter().enumerate() {
        let line_number = offset + 2;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if raw.starts_with(char::is_whitespace) {
            let key = current_key
                .clone()
                .ok_or_else(|| format!("line {line_number}: indented value without a key"))?;
            let block = blocks.entry(key).or_insert(Block::Empty);
            if let Some(item) = trimmed.strip_prefix("- ") {
                match block {
                    Block::List(items) => items.push(unquote(item.trim())),
                    Block::Empty => {
                        *block = Block::List(vec![unquote(item.trim())]);
                    }
                    Block::Map(_) => {
                        return Err(format!(
                            "line {line_number}: cannot mix list and map entries"
                        ))
                    }
                }
            } else {
                let (name, value) = trimmed
                    .split_once(':')
                    .ok_or_else(|| format!("line {line_number}: expected key: value"))?;
                let name = name.trim();
                if name.is_empty() {
                    return Err(format!("line {line_number}: empty key"));
                }
                match block {
                    Block::Map(entries) => {
                        entries.insert(name.to_string(), unquote(value.trim()));
                    }
                    Block::Empty => {
                        let mut entries = BTreeMap::new();
                        entries.insert(name.to_string(), unquote(value.trim()));
                        *block = Block::Map(entries);
                    }
                    Block::List(_) => {
                        return Err(format!(
                            "line {line_number}: cannot mix map and list entries"
                        ))
                    }
                }
            }
            continue;
        }
        let (key, value) = raw
            .split_once(':')
            .ok_or_else(|| format!("line {line_number}: expected key: value"))?;
        let key = key.trim();
        if key.is_empty() {
            return Err(format!("line {line_number}: empty key"));
        }
        let value = value.trim();
        current_key = Some(key.to_string());
        if value.is_empty() {
            blocks.entry(key.to_string()).or_insert(Block::Empty);
        } else if value.starts_with('[') {
            if !value.ends_with(']') {
                return Err(format!("line {line_number}: unterminated inline list"));
            }
            let inner = &value[1..value.len() - 1];
            let items: Vec<String> = if inner.trim().is_empty() {
                Vec::new()
            } else {
                inner.split(',').map(|item| unquote(item.trim())).collect()
            };
            frontmatter.lists.insert(key.to_string(), items);
            current_key = None;
        } else {
            frontmatter.scalars.insert(key.to_string(), unquote(value));
            current_key = None;
        }
    }
    for (key, block) in blocks {
        match block {
            Block::Empty => {
                frontmatter.scalars.entry(key).or_insert_with(String::new);
            }
            Block::List(items) => {
                frontmatter.lists.insert(key, items);
            }
            Block::Map(entries) => {
                frontmatter.maps.insert(key, entries);
            }
        }
    }
    let body = lines
        .get(end + 1..)
        .map(|rest| rest.join("\n"))
        .unwrap_or_default();
    Ok((frontmatter, body.trim().to_string()))
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 2 {
        let bytes = value.as_bytes();
        let first = bytes[0] as char;
        let last = bytes[value.len() - 1] as char;
        if (first == '"' && last == '"') || (first == '\'' && last == '\'') {
            return value[1..value.len() - 1].to_string();
        }
    }
    value.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scalars_lists_and_maps() {
        let text = "---\nname: reviewer\ntools: [read, grep]\npermissions:\n  shell: deny\nmode: subagent\n---\nBody here\n";
        let (front, body) = parse_document(text).unwrap();
        assert_eq!(front.scalar("name"), Some("reviewer"));
        assert_eq!(front.list("tools").unwrap(), vec!["read", "grep"]);
        assert_eq!(
            front
                .map("permissions")
                .unwrap()
                .get("shell")
                .map(String::as_str),
            Some("deny")
        );
        assert_eq!(body, "Body here");
    }

    #[test]
    fn parses_block_lists() {
        let text = "---\ntools:\n  - read\n  - 'grep'\n---\n";
        let (front, _) = parse_document(text).unwrap();
        assert_eq!(front.list("tools").unwrap(), vec!["read", "grep"]);
    }

    #[test]
    fn rejects_missing_or_unterminated_frontmatter() {
        assert!(parse_document("no frontmatter").is_err());
        assert!(parse_document("---\nname: x\n").is_err());
        assert!(parse_document("---\nnot a pair\n---\n").is_err());
    }
}
