//! A tiny XML parser, just enough for the DASH manifests TIDAL hands out
//! (attribute-heavy tags, no namespaces, no mixed content).

/// Element of the parsed tree.
#[derive(Debug, Clone, Default)]
pub struct XmlNode {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    /// Character data directly inside the element (not decoded).
    pub text: String,
    pub children: Vec<XmlNode>,
}

impl XmlNode {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Direct children with the given (case-insensitive) tag name.
    pub fn children_named(&self, name: &str) -> Vec<&XmlNode> {
        self.children
            .iter()
            .filter(|node| node.name.eq_ignore_ascii_case(name))
            .collect()
    }

    pub fn first(&self, name: &str) -> Option<&XmlNode> {
        self.children_named(name).into_iter().next()
    }

    /// Whether this element or anything below it has the given tag name.
    pub fn contains(&self, name: &str) -> bool {
        self.name.eq_ignore_ascii_case(name)
            || self.children.iter().any(|child| child.contains(name))
    }
}

/// Parse a document and return its root element.
pub fn parse(input: &str) -> Option<XmlNode> {
    let mut parser = Parser { input, pos: 0 };
    loop {
        parser.pos += parser.rest()?.find('<')?;
        if parser.starts_with("<!--") {
            parser.skip_after("-->");
        } else if parser.starts_with("<?") || parser.starts_with("<!") {
            parser.skip_after(">");
        } else if parser.starts_with("</") {
            return None;
        } else {
            return parser.element();
        }
    }
}

struct Parser<'a> {
    input: &'a str,
    pos: usize,
}

impl Parser<'_> {
    fn rest(&self) -> Option<&str> {
        self.input.get(self.pos..)
    }

    fn starts_with(&self, prefix: &str) -> bool {
        self.rest().is_some_and(|rest| rest.starts_with(prefix))
    }

    fn peek(&self) -> Option<char> {
        self.rest()?.chars().next()
    }

    fn bump(&mut self) {
        self.pos += self.peek().map_or(1, char::len_utf8);
    }

    fn skip_whitespace(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.bump();
        }
    }

    fn skip_after(&mut self, end: &str) {
        if let Some(offset) = self.rest().and_then(|rest| rest.find(end)) {
            self.pos += offset + end.len();
        } else {
            self.pos = self.input.len();
        }
    }

    fn expect(&mut self, expected: char) -> Option<()> {
        if self.peek() == Some(expected) {
            self.bump();
            Some(())
        } else {
            None
        }
    }

    /// Consume a tag or attribute name.
    fn name(&mut self) -> String {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_whitespace() || matches!(c, '/' | '>' | '=' | '?') {
                break;
            }
            self.bump();
        }
        self.input
            .get(start..self.pos)
            .unwrap_or_default()
            .to_string()
    }

    /// Consume up to (not including) `stop`, decoding entities.
    fn until(&mut self, stop: char) -> String {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c == stop {
                break;
            }
            self.bump();
        }
        let raw = self.input.get(start..self.pos).unwrap_or_default();
        decode_entities(raw)
    }

    fn element(&mut self) -> Option<XmlNode> {
        self.expect('<')?;
        let mut node = XmlNode {
            name: self.name(),
            ..XmlNode::default()
        };
        loop {
            self.skip_whitespace();
            match self.peek()? {
                '/' => {
                    self.bump();
                    self.expect('>')?;
                    return Some(node);
                }
                '>' => {
                    self.bump();
                    break;
                }
                _ => {
                    let key = self.name();
                    self.skip_whitespace();
                    self.expect('=')?;
                    self.skip_whitespace();
                    let quote = self.peek()?;
                    self.bump();
                    let value = self.until(quote);
                    self.bump();
                    node.attrs.push((key, value));
                }
            }
        }
        loop {
            let next = self.pos + self.rest()?.find('<')?;
            node.text.push_str(&decode_entities(
                self.input.get(self.pos..next).unwrap_or_default(),
            ));
            self.pos = next;
            if self.starts_with("<!--") || self.starts_with("<![CDATA[") {
                self.skip_after(if self.starts_with("<!--") {
                    "-->"
                } else {
                    "]]>"
                });
                continue;
            }
            if self.starts_with("</") {
                self.pos += 2;
                self.name();
                self.skip_whitespace();
                self.expect('>')?;
                return Some(node);
            }
            if let Some(child) = self.element() {
                node.children.push(child);
            }
        }
    }
}

fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_elements_and_attributes() {
        let doc = r#"<?xml version="1.0"?>
<MPD type="static" mediaPresentationDuration="PT2M3.5S">
  <BaseURL>https://&amp;cdn.example/a/</BaseURL>
  <!-- comment -->
  <Period id="1">
    <AdaptationSet mimeType="audio/mp4" contentType="audio">
      <Representation id="1" bandwidth="900" codecs="flac">
        <SegmentTemplate timescale="48000" media="$Number$.mp4" initialization="0.mp4"/>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;
        let root = parse(doc).unwrap();
        assert_eq!(root.name, "MPD");
        assert_eq!(root.attr("mediaPresentationDuration"), Some("PT2M3.5S"));
        assert_eq!(
            root.first("BaseURL").unwrap().text,
            "https://&cdn.example/a/"
        );
        let period = root.first("Period").unwrap();
        let set = period.first("AdaptationSet").unwrap();
        let rep = set.first("Representation").unwrap();
        assert_eq!(rep.attr("codecs"), Some("flac"));
        let template = rep.first("SegmentTemplate").unwrap();
        assert_eq!(template.attr("media"), Some("$Number$.mp4"));
        assert_eq!(template.attr("timescale"), Some("48000"));
        assert!(root.contains("SegmentTemplate"));
        assert!(!root.contains("ContentProtection"));
    }

    #[test]
    fn rejects_plain_text() {
        assert!(parse("not xml").is_none());
        assert!(parse("<a>").is_none());
    }
}
