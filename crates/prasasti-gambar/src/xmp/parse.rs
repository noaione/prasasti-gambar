//! The RDF walker. It follows the reference's scanner instead of a strict XML
//! parser, so damaged packets yield the same properties and warnings.

use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A simple property value with its property path, as the reference reports
/// it to its tag handler.
pub(super) struct Property {
    pub props: Vec<String>,
    pub value: String,
    pub attrs: HashMap<String, String>,
}

pub(super) enum Event {
    Property(Property),
    /// `rdf:about` and `x:xmptk`, stored under fixed tags.
    Special(&'static str, String),
    /// A property kept for rewriting: its path, its value as written and its
    /// attributes.
    Capture(Vec<String>, String, BTreeMap<String, String>),
}

/// Attributes the writer keeps on their element rather than as properties.
const RECOGNIZED: &[&str] = &[
    "rdf:about",
    "x:xmptk",
    "x:xaptk",
    "rdf:parseType",
    "rdf:nodeID",
    "et:toolkit",
    "rdf:xmlns",
    "lastUpdate",
];

/// A blank node: the paths that name its nodeID and the properties under it,
/// by the path after the node, as the reference's `SaveBlankInfo` keeps them.
#[derive(Default)]
struct Blank {
    pre: BTreeSet<String>,
    post: BTreeMap<String, Saved>,
}

/// A property under a blank node: its value, attributes and original path.
type Saved = (String, BTreeMap<String, String>, Vec<String>);

pub(super) struct Parser<'a> {
    data: &'a [u8],
    uri2ns: &'a HashMap<&'static str, &'static str>,
    known_prefix: &'a dyn Fn(&str) -> bool,
    xlat: HashMap<String, String>,
    cur_ns: HashMap<String, String>,
    /// Canonical prefixes for URIs outside the known XMP namespaces.
    pub cur_uri: HashMap<String, String>,
    pub events: Vec<Event>,
    pub warnings: Vec<String>,
    /// Capture properties for rewriting instead of reading them.
    capture: bool,
    pub svg: bool,
    pub xisf: bool,
    pub xisf_structured: bool,
    pub capture_one: bool,
    /// Prefixes the packet declares and their URIs, first declaration first.
    pub ns_used: Vec<(String, String)>,
    /// The first `rdf:about`, as written.
    pub about: Option<String>,
    /// A problem that stops a rewrite.
    pub error: Option<String>,
    /// Set at the start of each outermost list, so list items join only
    /// within one list.
    pub list_starts: Vec<usize>,
    /// The nodeID that the element being parsed sits under.
    node: Option<String>,
    blanks: BTreeMap<String, Blank>,
}

fn name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':' | b'.') || byte >= 0x80
}

fn find(data: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    data.get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|at| from + at + needle.len())
}

enum Token {
    /// `<?...>` or `</...>`, which only stop the scan from running past them.
    Skip,
    Cdata,
    Comment(usize),
    Element(usize, usize, usize),
}

/// Finds `<([?/]?)([-\w:.\x80-\xff]+|!--)([^>]*)>|(<!\[CDATA\[)`, returning the
/// token and the position after it.
fn next_token(data: &[u8], mut pos: usize) -> Option<(Token, usize)> {
    loop {
        let at = pos + data.get(pos..)?.iter().position(|byte| *byte == b'<')?;
        let mut cursor = at + 1;
        let closing = matches!(data.get(cursor), Some(b'?' | b'/'));
        if closing {
            cursor += 1;
        }
        let name_start = cursor;
        if !closing && data[cursor..].starts_with(b"!--") {
            cursor += 3;
        } else {
            while data.get(cursor).copied().is_some_and(name_byte) {
                cursor += 1;
            }
        }
        if cursor > name_start
            && let Some(gt) = data[cursor..].iter().position(|byte| *byte == b'>')
        {
            let end = cursor + gt + 1;
            let token = if closing {
                Token::Skip
            } else if data[name_start..cursor] == *b"!--" {
                Token::Comment(cursor)
            } else {
                Token::Element(name_start, cursor, cursor + gt)
            };
            return Some((token, end));
        }
        if !closing && data[at + 1..].starts_with(b"![CDATA[") {
            return Some((Token::Cdata, at + 9));
        }
        pos = at + 1;
    }
}

/// Splits element attributes the way the reference's loop does.
fn attributes(text: &[u8]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < text.len() {
        // the leftmost `(\S+?)\s*=\s*(['"])`
        let Some(found) = (pos..text.len()).find_map(|eq| {
            if text[eq] != b'=' {
                return None;
            }
            let mut after = eq + 1;
            while text.get(after).is_some_and(u8::is_ascii_whitespace) {
                after += 1;
            }
            let quote = *text.get(after).filter(|q| matches!(q, b'"' | b'\''))?;
            let mut end = eq;
            while end > pos && text[end - 1].is_ascii_whitespace() {
                end -= 1;
            }
            let mut start = end;
            while start > pos && !text[start - 1].is_ascii_whitespace() {
                start -= 1;
            }
            (start < end).then_some((start, end, after + 1, quote))
        }) else {
            break;
        };
        let (start, end, value_start, quote) = found;
        let Some(close) = text[value_start..].iter().position(|byte| *byte == quote) else {
            break;
        };
        out.push((
            String::from_utf8_lossy(&text[start..end]).into_owned(),
            String::from_utf8_lossy(&text[value_start..value_start + close]).into_owned(),
        ));
        pos = value_start + close + 1;
    }
    out
}

const IGNORED_NAMESPACES: &[&str] = &["x", "rdf", "xmlns", "xml", "svg", "office"];
const IGNORED_ET: &[&str] = &[
    "et:desc",
    "et:prt",
    "et:val",
    "et:id",
    "et:tagid",
    "et:toolkit",
    "et:table",
    "et:index",
];

impl<'a> Parser<'a> {
    pub fn new(
        data: &'a [u8],
        uri2ns: &'a HashMap<&'static str, &'static str>,
        known_prefix: &'a dyn Fn(&str) -> bool,
    ) -> Self {
        Self {
            data,
            uri2ns,
            known_prefix,
            xlat: HashMap::new(),
            cur_ns: HashMap::new(),
            cur_uri: HashMap::new(),
            events: Vec::new(),
            warnings: Vec::new(),
            capture: false,
            svg: false,
            xisf: false,
            xisf_structured: false,
            capture_one: false,
            ns_used: Vec::new(),
            about: None,
            error: None,
            list_starts: Vec::new(),
            node: None,
            blanks: BTreeMap::new(),
        }
    }

    /// Switches to the writer's capture of raw properties.
    pub fn capturing(mut self) -> Self {
        self.capture = true;
        self
    }

    /// Translates a namespace declaration, returning the prefix to use in
    /// this scope, `Some("")` to drop a translation, or `None` to keep it.
    /// A URI fixed by toggling its trailing slash is replaced in place.
    fn declare(&mut self, prefix: &str, uri: &mut String) -> Option<String> {
        let mut standard = self.uri2ns.get(uri.as_str()).copied();
        if standard.is_none() {
            // the reference also accepts the URI with its trailing slash toggled
            let other = uri
                .strip_suffix('/')
                .map_or_else(|| format!("{uri}/"), str::to_owned);
            standard = self.uri2ns.get(other.as_str()).copied();
            if standard.is_some() {
                *uri = other;
                let warning = format!("[minor] Fixed incorrect URI for xmlns:{prefix}");
                if !self.warnings.contains(&warning) {
                    self.warnings.push(warning);
                }
            } else {
                standard = self.other_version(uri);
            }
        }
        if let Some(standard) = standard {
            if standard != prefix {
                return Some(standard.to_owned());
            }
            return self.xlat.contains_key(prefix).then(String::new);
        }
        let uri = uri.as_str();
        if let Some(used) = self.cur_ns.get(uri) {
            return (used != prefix).then(|| used.clone());
        }
        let mut used = prefix.to_owned();
        let mut renamed = None;
        if self.cur_uri.contains_key(prefix) || (self.known_prefix)(prefix) {
            let index = (0..)
                .find(|i| !self.cur_uri.contains_key(&format!("tmp{i}")))
                .expect("free prefix");
            used = format!("tmp{index}");
            renamed = Some(used.clone());
        }
        self.cur_ns.insert(uri.to_owned(), used.clone());
        self.cur_uri.insert(used, uri.to_owned());
        renamed
    }

    /// The standard namespace whose URI differs only in the first `/N.N`
    /// path segment, as the reference matches it.
    fn other_version(&self, uri: &str) -> Option<&'static str> {
        let version = |text: &str| {
            let (major, minor) = text.split_once('.')?;
            let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
            (digits(major) && digits(minor)).then_some(())
        };
        // the leftmost "/digits.digits" followed by "/" or the end
        let (start, end) = uri.match_indices('/').find_map(|(at, _)| {
            let rest = &uri[at + 1..];
            let end = rest.find('/').unwrap_or(rest.len());
            version(&rest[..end]).map(|()| (at + 1, at + 1 + end))
        })?;
        let (head, tail) = (&uri[..start], &uri[end..]);
        // the reference takes whichever its hash yields first; the smallest URI keeps this stable
        self.uri2ns
            .iter()
            .filter(|(known, _)| {
                known
                    .strip_prefix(head)
                    .and_then(|rest| rest.strip_suffix(tail))
                    .is_some_and(|middle| version(middle).is_some())
            })
            .min_by_key(|(known, _)| **known)
            .map(|(_, ns)| *ns)
    }

    /// Parses the elements between `start` and `end`; returns how many it found.
    pub fn element(&mut self, mut start: usize, end: usize, props: &mut Vec<String>) -> isize {
        if props.len() >= 128 {
            let message = "XMP property nesting exceeds the limit";
            if self
                .warnings
                .last()
                .is_none_or(|previous| previous != message)
            {
                self.warnings.push(message.into());
            }
            return -1;
        }
        let data = self.data;
        let top = props.is_empty();
        let outer_node = self.node.clone();
        let mut count: isize = 0;
        let mut items = 0usize;
        let saved = self.xlat.clone();
        let mut error = None;
        let mut pos = start;
        loop {
            if pos + 4 > end {
                break;
            }
            let Some((token, after)) = next_token(data, pos).filter(|(_, at)| *at <= end) else {
                break;
            };
            pos = after;
            let (name_start, name_end, attrs_end) = match token {
                Token::Skip => continue,
                Token::Cdata => match find(data, pos, b"]]>").filter(|at| *at <= end) {
                    Some(at) => {
                        pos = at;
                        continue;
                    }
                    None => {
                        error = Some("Missing CDATA terminator".to_owned());
                        break;
                    }
                },
                Token::Comment(text_start) => {
                    if data[text_start..after - 1].ends_with(b"--") {
                        continue;
                    }
                    match find(data, pos, b"-->") {
                        Some(at) => {
                            pos = at;
                            continue;
                        }
                        None => break,
                    }
                }
                Token::Element(a, b, c) => (a, b, c),
            };
            let raw_name = String::from_utf8_lossy(&data[name_start..name_end]).into_owned();
            let mut attr_text = &data[name_end..attrs_end];
            let value_start = after;
            let mut value_end = value_start;
            let mut was_comment = false;
            if let Some(trimmed) = attr_text.strip_suffix(b"/") {
                attr_text = trimmed;
            } else {
                let mut nesting = 1;
                let mut cursor = after;
                loop {
                    let Some(lt) = data[cursor..end.max(cursor)]
                        .iter()
                        .position(|byte| *byte == b'<')
                        .map(|at| cursor + at)
                    else {
                        error = Some(format!("XMP format error (no closing tag for {raw_name})"));
                        break;
                    };
                    let mut at = lt + 1;
                    let close = data.get(at) == Some(&b'/');
                    if close {
                        at += 1;
                    }
                    if data[at..].starts_with(raw_name.as_bytes()) {
                        let mut tail = at + raw_name.len();
                        let extra = tail;
                        while data.get(tail).copied().is_some_and(name_byte) {
                            tail += 1;
                        }
                        if let Some(gt) = data[tail..].iter().position(|byte| *byte == b'>') {
                            let gt = tail + gt;
                            cursor = gt + 1;
                            if cursor > end {
                                error = Some(format!(
                                    "XMP format error (no closing tag for {raw_name})"
                                ));
                                break;
                            }
                            if tail > extra {
                                continue;
                            }
                            if close {
                                nesting -= 1;
                                if nesting == 0 {
                                    value_end = lt;
                                    break;
                                }
                                continue;
                            }
                            if data[gt - 1] != b'/' || gt - 1 < tail {
                                nesting += 1;
                            }
                            continue;
                        }
                    }
                    if !close && data[lt + 1..].starts_with(b"![CDATA[") {
                        match find(data, lt, b"]]>").filter(|at| *at <= end) {
                            Some(at) => cursor = at,
                            None => {
                                error = Some("Missing CDATA terminator".to_owned());
                                break;
                            }
                        }
                        continue;
                    }
                    if !close && data[lt + 1..].starts_with(b"!--") {
                        match find(data, lt, b"-->").filter(|at| *at <= end) {
                            Some(at) => {
                                cursor = at;
                                was_comment = true;
                            }
                            None => {
                                error = Some("Missing comment terminator".to_owned());
                                break;
                            }
                        }
                        continue;
                    }
                    cursor = lt + 1;
                }
                if error.is_some() {
                    break;
                }
            }
            let next = if value_end > value_start {
                // after the closing tag
                find(data, value_end, b">").unwrap_or(end)
            } else {
                after
            };

            let mut attrs: Vec<(String, String)> = Vec::new();
            let mut values: HashMap<String, String> = HashMap::new();
            for (mut attr, mut value) in attributes(attr_text) {
                if let Some((prefix, _)) = attr.split_once(':') {
                    if prefix == "xmlns" {
                        let declared = attr[6..].to_owned();
                        if let Some(new) = self.declare(&declared, &mut value) {
                            if new.is_empty() {
                                self.xlat.remove(&declared);
                            } else {
                                self.xlat.insert(declared.clone(), new.clone());
                                attr = format!("xmlns:{new}");
                                for (old, _) in &mut attrs {
                                    if let Some(rest) = old.strip_prefix(&format!("{declared}:"))
                                        && declared != new
                                    {
                                        let renamed = format!("{new}:{rest}");
                                        if let Some(v) = values.remove(old) {
                                            values.insert(renamed.clone(), v);
                                        }
                                        *old = renamed;
                                    }
                                }
                            }
                        }
                    } else if let Some(new) = self.xlat.get(prefix) {
                        attr = format!("{new}{}", &attr[prefix.len()..]);
                    }
                }
                values.insert(attr.clone(), value.clone());
                attrs.push((attr, value));
            }
            let mut prop = raw_name.clone();
            if let Some((prefix, _)) = prop.split_once(':')
                && let Some(new) = self.xlat.get(prefix)
            {
                prop = format!("{new}{}", &prop[prefix.len()..]);
            }
            let mut parse_resource = false;
            let attribute_value = if self.capture_one
                && value_start == value_end
                && values.contains_key("K")
                && values.contains_key("V")
            {
                prop = values.remove("K").expect("settings key");
                values.remove("V")
            } else if self.xisf
                && (prop == "Property" || (self.xisf_structured && values.contains_key("id")))
            {
                if let Some(id) = values.remove("id") {
                    prop = id.strip_prefix("XISF:").unwrap_or(&id).to_owned();
                }
                values.remove("type");
                values.remove("value")
            } else {
                None
            };
            if prop == "rdf:li" {
                if items == 0 && !props.iter().any(|p| p.starts_with("rdf:li ")) {
                    self.list_starts.push(self.events.len());
                }
                prop = format!("rdf:li {}{items}", items.to_string().len());
                items += 1;
            } else if prop == "rdf:Description" {
                if props.iter().any(|p| p == "rdf:Description") {
                    parse_resource = true;
                    values.insert("rdf:parseType".into(), "Resource".into());
                }
            } else if prop == "xmp:xmpmeta" {
                prop = "x:xmpmeta".into();
            }
            let mut node = outer_node.clone();
            if let Some(id) = values.remove("rdf:nodeID") {
                prop = format!("{prop} #{id}");
                node = Some(id);
                // a node is never folded into its parent
                parse_resource = false;
            }
            if !parse_resource {
                props.push(prop.clone());
            }

            if self.svg
                && let Some(section) = props.get(1)
            {
                let section = section.rsplit(':').next().unwrap_or(section);
                if !matches!(section, "metadata" | "desc" | "title") {
                    props.pop();
                    start = next;
                    if start >= end {
                        break;
                    }
                    pos = start;
                    continue;
                }
            }
            let mut shorthand = false;
            let mut ignored = None;
            for (short, _) in &attrs {
                if self.xisf && matches!(prop.as_str(), "xisf" | "Metadata" | "Property") {
                    break;
                }
                let Some(short_value) = values.get(short).cloned() else {
                    continue;
                };
                let (ns, full) = match short.split_once(':') {
                    Some((ns, _)) => (ns.to_owned(), short.clone()),
                    None => match prop.split_once(':') {
                        Some((ns, _)) => (ns.to_owned(), format!("{ns}:{short}")),
                        None => (String::new(), short.clone()),
                    },
                };
                if full == "rdf:about" && self.about.is_none() {
                    self.about = Some(short_value.clone());
                }
                if self.capture {
                    if ns == "xmlns" {
                        let name = &full[6..];
                        let standard = self.uri2ns.get(short_value.as_str()).copied();
                        if !matches!(standard, Some("x" | "iX"))
                            && !self.ns_used.iter().any(|(used, _)| used == name)
                        {
                            self.ns_used.push((name.to_owned(), short_value.clone()));
                        }
                        values.remove(short);
                        continue;
                    }
                    if RECOGNIZED.contains(&full.as_str()) {
                        continue;
                    }
                }
                if IGNORED_NAMESPACES.contains(&ns.as_str()) || IGNORED_ET.contains(&full.as_str())
                {
                    ignored = Some(full.clone());
                    if self.capture {
                        continue;
                    }
                    let special = match full.as_str() {
                        "rdf:about" => Some("rdf"),
                        "x:xmptk" | "x:xaptk" => Some("x"),
                        _ => None,
                    };
                    if let Some(table) = special
                        && !short_value.is_empty()
                    {
                        self.events
                            .push(Event::Special(table, unescape(&short_value)));
                    }
                    continue;
                }
                values.remove(short);
                props.push(full);
                if node.is_some() {
                    self.save_blank(props, short_value, BTreeMap::new());
                } else {
                    self.events.push(if self.capture {
                        Event::Capture(props.clone(), short_value, BTreeMap::new())
                    } else {
                        Event::Property(Property {
                            props: props.clone(),
                            value: short_value,
                            attrs: HashMap::new(),
                        })
                    });
                }
                props.pop();
                shorthand = true;
            }

            let nested = value_start != value_end && {
                self.node.clone_from(&node);
                let mut inner = props.clone();
                self.element(value_start, value_end, &mut inner) != 0
            };
            if self.capture {
                if nested {
                    if let Some(ignored) = ignored {
                        self.error = Some(format!("Can't handle XMP attribute '{ignored}'"));
                    }
                } else if !shorthand || value_end != value_start {
                    let mut value =
                        String::from_utf8_lossy(&data[value_start..value_end]).into_owned();
                    if prop == "rdf:Description" {
                        value = strip_comments(&value).trim().to_owned();
                    }
                    if node.is_some() {
                        self.save_blank(props, value, values.into_iter().collect());
                    } else {
                        self.events.push(Event::Capture(
                            props.clone(),
                            value,
                            values.into_iter().collect(),
                        ));
                    }
                }
            } else if !nested {
                let mut value = attribute_value.unwrap_or_else(|| {
                    String::from_utf8_lossy(&data[value_start..value_end]).into_owned()
                });
                let mut was_empty = false;
                if prop == "rdf:Description" && !value.is_empty() {
                    value = strip_comments(&value).trim().to_owned();
                } else if was_comment && !value.is_empty() {
                    value = strip_comments(&value);
                }
                if value.is_empty() {
                    let from = |key: &str| {
                        attributes(attr_text)
                            .into_iter()
                            .find(|(name, _)| name == key)
                            .map(|(_, v)| v)
                    };
                    if let Some(v) = from("rdf:value")
                        .or_else(|| from("rdf:resource"))
                        .or_else(|| from("rdf:about"))
                    {
                        value = v;
                        was_empty = true;
                    }
                }
                if !value.is_empty() || !shorthand {
                    let last = props.last().map_or("", String::as_str);
                    if node.is_some() {
                        self.save_blank(props, value, BTreeMap::new());
                    } else if last == "rdf:type" && was_empty {
                    } else if matches!(last, "et:desc" | "et:prt" | "et:val")
                        && (count > 0 || last == "et:desc")
                    {
                        count -= 1;
                    } else {
                        self.events.push(Event::Property(Property {
                            props: props.clone(),
                            value,
                            attrs: values,
                        }));
                    }
                }
            }
            if !parse_resource {
                props.pop();
            }
            count += 1;
            start = next;
            if start >= end {
                break;
            }
            pos = start;
            while pos < end && data[pos].is_ascii_whitespace() {
                pos += 1;
            }
        }
        if let Some(error) = error {
            self.warnings.push(error);
        }
        self.xlat = saved;
        if top {
            self.resolve_blanks();
        }
        count
    }

    /// The reference's `SaveBlankInfo`: splits the path at each nodeID.
    fn save_blank(&mut self, props: &[String], value: String, attrs: BTreeMap<String, String>) {
        for (at, prop) in props.iter().enumerate().skip(1) {
            let Some((name, id)) = prop.rsplit_once(" #") else {
                continue;
            };
            let mut pre = props[..at].join("/");
            let mut post: String = props[at + 1..].iter().map(|p| format!("/{p}")).collect();
            // the node's own element ends the referencing path and starts the
            // properties of the node
            if name != "rdf:Description" {
                if post.is_empty() {
                    pre = format!("{pre}/{name}");
                } else {
                    post = format!("/{name}{post}");
                }
            }
            let blank = self.blanks.entry(id.to_owned()).or_default();
            blank.pre.insert(pre);
            if !post.is_empty() || !value.is_empty() {
                blank
                    .post
                    .insert(post, (value.clone(), attrs.clone(), props.to_vec()));
            }
        }
    }

    /// The reference's `ProcessBlankInfo`: joins each referencing path with
    /// the node's properties, then reads properties of unreferenced nodes in
    /// place.
    fn resolve_blanks(&mut self) {
        for blank in std::mem::take(&mut self.blanks).into_values() {
            let mut unused: BTreeSet<&String> = blank.post.keys().collect();
            for pre in blank
                .pre
                .iter()
                .filter(|pre| pre.contains("/rdf:Description/"))
            {
                for (post, (value, attrs, _)) in &blank.post {
                    let props = format!("{pre}{post}")
                        .split('/')
                        .map(str::to_owned)
                        .collect();
                    self.blank_event(props, value.clone(), attrs.clone());
                    unused.remove(post);
                }
            }
            for post in unused {
                let (value, attrs, props) = &blank.post[post];
                self.blank_event(props.clone(), value.clone(), attrs.clone());
            }
        }
    }

    fn blank_event(&mut self, props: Vec<String>, value: String, attrs: BTreeMap<String, String>) {
        // the reference passes no attributes when reading
        self.events.push(if self.capture {
            Event::Capture(props, value, attrs)
        } else {
            Event::Property(Property {
                props,
                value,
                attrs: HashMap::new(),
            })
        });
    }
}

fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("<!--") {
        out.push_str(&rest[..at]);
        match rest[at..].find("-->") {
            Some(close) => rest = &rest[at + close + 3..],
            None => {
                rest = &rest[at..];
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Replaces XML character references; unknown entities stay as written.
pub(super) fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let body_len = rest[1..]
            .bytes()
            .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_' || *byte == b'#')
            .count();
        let body = &rest[1..1 + body_len];
        let decoded = (rest.as_bytes().get(1 + body_len) == Some(&b';') && body_len > 0)
            .then(|| match body {
                "quot" => Some('"'),
                "amp" => Some('&'),
                "apos" => Some('\''),
                "lt" => Some('<'),
                "gt" => Some('>'),
                _ => body
                    .strip_prefix("#x")
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .or_else(|| body.strip_prefix('#').and_then(|d| d.parse().ok()))
                    .and_then(char::from_u32),
            })
            .flatten();
        match decoded {
            Some(ch) => {
                out.push(ch);
                rest = &rest[body_len + 2..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_follow_the_reference_split() {
        assert_eq!(
            attributes(br#" a:b="1" c = '2' d"#),
            [("a:b".into(), "1".into()), ("c".into(), "2".into())]
        );
    }

    #[test]
    fn entities_unescape() {
        assert_eq!(unescape("a&amp;b&#65;&#x42;&bad;"), "a&bAB&bad;");
    }
}
