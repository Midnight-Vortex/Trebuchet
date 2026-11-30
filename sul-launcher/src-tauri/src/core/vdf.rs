//! Minimaler Parser für Valve-KeyValues (libraryfolders.vdf, appmanifest_*.acf).

#[derive(Debug, Clone, PartialEq)]
pub enum Vdf {
    Str(String),
    Obj(Vec<(String, Vdf)>),
}

impl Vdf {
    /// Wert eines Schlüssels (ohne Beachtung der Groß-/Kleinschreibung).
    pub fn get(&self, key: &str) -> Option<&Vdf> {
        match self {
            Vdf::Obj(items) => items.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v),
            Vdf::Str(_) => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Vdf::Str(s) => Some(s),
            Vdf::Obj(_) => None,
        }
    }

    pub fn entries(&self) -> &[(String, Vdf)] {
        match self {
            Vdf::Obj(items) => items,
            Vdf::Str(_) => &[],
        }
    }
}

enum Tok {
    Str(String),
    Open,
    Close,
}

pub fn parse(text: &str) -> Result<Vdf, String> {
    let tokens = tokenize(text)?;
    let mut pos = 0;
    parse_obj(&tokens, &mut pos, true)
}

fn tokenize(text: &str) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' => out.push(Tok::Open),
            '}' => out.push(Tok::Close),
            '"' => {
                let mut s = String::new();
                loop {
                    match chars.next() {
                        None => return Err("VDF: Zeichenkette ohne Ende".into()),
                        Some('\\') => match chars.next() {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some(other) => s.push(other),
                            None => return Err("VDF: Zeichenkette ohne Ende".into()),
                        },
                        Some('"') => break,
                        Some(other) => s.push(other),
                    }
                }
                out.push(Tok::Str(s));
            }
            '/' if chars.peek() == Some(&'/') => {
                for n in chars.by_ref() {
                    if n == '\n' {
                        break;
                    }
                }
            }
            c if c.is_whitespace() => {}
            c => {
                let mut s = String::from(c);
                while let Some(&n) = chars.peek() {
                    if n.is_whitespace() || n == '{' || n == '}' || n == '"' {
                        break;
                    }
                    s.push(n);
                    chars.next();
                }
                out.push(Tok::Str(s));
            }
        }
    }
    Ok(out)
}

fn parse_obj(tokens: &[Tok], pos: &mut usize, top: bool) -> Result<Vdf, String> {
    let mut items = Vec::new();
    loop {
        match tokens.get(*pos) {
            None if top => return Ok(Vdf::Obj(items)),
            None => return Err("VDF: schließende Klammer fehlt".into()),
            Some(Tok::Close) if top => return Err("VDF: unerwartete schließende Klammer".into()),
            Some(Tok::Close) => {
                *pos += 1;
                return Ok(Vdf::Obj(items));
            }
            Some(Tok::Open) => return Err("VDF: unerwartete öffnende Klammer".into()),
            Some(Tok::Str(key)) => {
                let key = key.clone();
                *pos += 1;
                match tokens.get(*pos) {
                    Some(Tok::Str(value)) => {
                        items.push((key, Vdf::Str(value.clone())));
                        *pos += 1;
                    }
                    Some(Tok::Open) => {
                        *pos += 1;
                        let obj = parse_obj(tokens, pos, false)?;
                        items.push((key, obj));
                    }
                    _ => return Err(format!("VDF: kein Wert für \"{key}\"")),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_values_escapes_and_comments() {
        let text = "// Kommentar\n\"root\"\n{\n\t\"path\"\t\t\"C:\\\\Games\\\\Steam\"\n\t\"inner\" { \"a\" \"1\" }\n}\n";
        let v = parse(text).unwrap();
        let root = v.get("ROOT").unwrap();
        assert_eq!(root.get("path").unwrap().as_str(), Some("C:\\Games\\Steam"));
        assert_eq!(root.get("inner").unwrap().get("a").unwrap().as_str(), Some("1"));
        assert!(root.get("fehlt").is_none());
    }

    #[test]
    fn rejects_broken_text() {
        assert!(parse("\"a\" { \"b\" \"c\"").is_err());
        assert!(parse("\"a\" \"b").is_err());
        assert!(parse("}").is_err());
    }
}
