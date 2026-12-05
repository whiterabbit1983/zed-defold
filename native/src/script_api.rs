//! Convert Defold script API YAML into a LuaLS library.
use anyhow::{bail, ensure, Result};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use std::{
    collections::{HashMap, HashSet},
    fmt,
};

const MAX_BYTES: usize = 16_000_000;
const MAX_NODES: usize = 250_000;
const MAX_DEPTH: usize = 100;

// deserialize_any discovers containers but coerces plain scalars (e.g. Null).
// Record the shape, then replay with deserialize_str for the original spelling.
// Both passes limit alias expansion before allocating an expanded document.
#[derive(Copy, Clone)]
enum Shape {
    Scalar,
    List,
    Map,
}
struct Survey<'a> {
    shapes: &'a mut Vec<Shape>,
    bytes: &'a mut usize,
    depth: usize,
}
impl Survey<'_> {
    fn child(&mut self) -> Survey<'_> {
        Survey {
            shapes: self.shapes,
            bytes: self.bytes,
            depth: self.depth + 1,
        }
    }
}
impl<'de> DeserializeSeed<'de> for Survey<'_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        if self.depth > MAX_DEPTH || self.shapes.len() >= MAX_NODES {
            return Err(de::Error::custom("script_api too large or deeply nested"));
        }
        d.deserialize_any(self)
    }
}
macro_rules! scalar_visit { ($($f:ident:$t:ty),*) => { $(fn $f<E: de::Error>(self, _: $t) -> Result<(), E> { self.visit_unit() })* }; }
impl<'de> Visitor<'de> for Survey<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a YAML scalar, sequence or mapping")
    }
    fn visit_unit<E: de::Error>(self) -> Result<(), E> {
        self.shapes.push(Shape::Scalar);
        Ok(())
    }
    // serde_yaml_ng emits visit_none only for an empty document. A plain
    // null scalar goes through visit_unit and still has a spelling to read.
    fn visit_none<E: de::Error>(self) -> Result<(), E> {
        Ok(())
    }
    scalar_visit!(visit_bool:bool, visit_i64:i64, visit_u64:u64, visit_i128:i128, visit_u128:u128, visit_f64:f64);
    fn visit_str<E: de::Error>(self, s: &str) -> Result<(), E> {
        charge(self.bytes, s.len())?;
        self.visit_unit()
    }
    fn visit_seq<A: SeqAccess<'de>>(mut self, mut a: A) -> Result<(), A::Error> {
        self.shapes.push(Shape::List);
        while a.next_element_seed(self.child())?.is_some() {}
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(mut self, mut a: A) -> Result<(), A::Error> {
        self.shapes.push(Shape::Map);
        while a.next_key_seed(self.child())?.is_some() {
            a.next_value_seed(self.child())?;
        }
        Ok(())
    }
}
fn charge<E: de::Error>(left: &mut usize, n: usize) -> Result<(), E> {
    *left = left
        .checked_sub(n)
        .ok_or_else(|| E::custom("script_api too large"))?;
    Ok(())
}

type Row = HashMap<String, Node>;
#[derive(Debug)]
enum Node {
    Scalar(String),
    List(Vec<Node>),
    Map(Row),
}
struct Load<'a> {
    shapes: std::slice::Iter<'a, Shape>,
    bytes: usize,
}
impl<'de> DeserializeSeed<'de> for &mut Load<'_> {
    type Value = Node;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Node, D::Error> {
        match self.shapes.next() {
            Some(Shape::Scalar) => d.deserialize_str(self),
            Some(Shape::List) => d.deserialize_seq(self),
            Some(Shape::Map) => d.deserialize_map(self),
            None => Err(de::Error::custom("unexpected YAML node")),
        }
    }
}
impl<'de> Visitor<'de> for &mut Load<'_> {
    type Value = Node;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("script_api YAML")
    }
    fn visit_str<E: de::Error>(self, s: &str) -> Result<Node, E> {
        charge(&mut self.bytes, s.len())?;
        Ok(Node::Scalar(s.to_owned()))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Node, A::Error> {
        let mut v = vec![];
        while let Some(n) = a.next_element_seed(&mut *self)? {
            v.push(n)
        }
        Ok(Node::List(v))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Node, A::Error> {
        let mut m = Row::new();
        while let Some(n) = a.next_key_seed(&mut *self)? {
            let Node::Scalar(k) = n else {
                return Err(de::Error::custom("expected scalar key"));
            };
            m.insert(k, a.next_value_seed(&mut *self)?);
        }
        Ok(Node::Map(m))
    }
}
fn scalar(n: Option<&Node>) -> Option<&str> {
    if let Some(Node::Scalar(s)) = n {
        Some(s)
    } else {
        None
    }
}
fn items(n: Option<&Node>) -> &[Node] {
    match n {
        Some(Node::List(v)) => v,
        Some(n) => std::slice::from_ref(n),
        None => &[],
    }
}
fn rows(n: Option<&Node>) -> impl Iterator<Item = &Row> {
    items(n)
        .iter()
        .filter_map(|n| if let Node::Map(r) = n { Some(r) } else { None })
}
fn desc(r: &Row) -> &str {
    scalar(r.get("desc").or_else(|| r.get("description")))
        .unwrap_or("")
        .trim()
}
fn oneline(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn note(r: &Row) -> String {
    let s = oneline(desc(r));
    if s.is_empty() {
        s
    } else {
        format!(" # {s}")
    }
}
fn plain(s: &str) -> bool {
    let mut b = s.bytes();
    b.next()
        .is_some_and(|c| c == b'_' || c.is_ascii_alphabetic())
        && b.all(|c| c == b'_' || c.is_ascii_alphanumeric())
}
fn ident(s: &str) -> bool {
    plain(s)
        && !matches!(
            s,
            "and"
                | "break"
                | "do"
                | "else"
                | "elseif"
                | "end"
                | "false"
                | "for"
                | "function"
                | "goto"
                | "if"
                | "in"
                | "local"
                | "nil"
                | "not"
                | "or"
                | "repeat"
                | "return"
                | "then"
                | "true"
                | "until"
                | "while"
        )
}
fn types(n: Option<&Node>) -> String {
    let mut seen = HashSet::new();
    let mut result = vec![];
    for s in items(n)
        .iter()
        .filter_map(|n| scalar(Some(n)))
        .flat_map(|s| s.split('|'))
        .map(str::trim)
    {
        let base = s.strip_suffix('?').unwrap_or(s).trim_end_matches("[]");
        if !base.split('.').all(plain) {
            continue;
        }
        let alias = match base {
            "float" | "double" | "constant" => "number",
            "int" => "integer",
            "bool" => "boolean",
            "array" | "object" => "table",
            "void" => "nil",
            x => x,
        };
        let t = format!("{alias}{}", &s[base.len()..]);
        if seen.insert(t.clone()) {
            result.push(t)
        }
    }
    if result.is_empty() {
        "any".into()
    } else {
        result.join("|")
    }
}
fn optional(r: &Row) -> bool {
    scalar(r.get("optional")).is_some_and(|s| s.eq_ignore_ascii_case("true"))
}
fn params(r: &Row) -> Vec<(String, &'static str, &Row)> {
    let p: Vec<_> = rows(r.get("parameters")).collect();
    let len = p.len();
    let mut used = HashSet::new();
    p.into_iter()
        .enumerate()
        .map(|(i, r)| {
            let raw = scalar(r.get("name")).unwrap_or("");
            let inner = raw.strip_prefix('[').and_then(|s| s.strip_suffix(']'));
            let mut name = inner.unwrap_or(raw).to_string();
            if !(ident(&name) || name == "..." && i + 1 == len) || used.contains(&name) {
                name = format!("arg{}", i + 1);
                while used.contains(&name) {
                    name.push('_')
                }
            }
            used.insert(name.clone());
            let opt = if (inner.is_some() || optional(r)) && name != "..." {
                "?"
            } else {
                ""
            };
            (name, opt, r)
        })
        .collect()
}
fn children(r: &Row) -> impl Iterator<Item = &Row> {
    let n = r.get("members").filter(|n| match n {
        Node::List(v) => !v.is_empty(),
        Node::Map(m) => !m.is_empty(),
        Node::Scalar(s) => !s.is_empty(),
    });
    rows(n.or_else(|| r.get("parameters")))
}
fn returns(r: &Row) -> Option<&Node> {
    r.get("returns").or_else(|| r.get("return"))
}
fn ret_types(r: &Row) -> Vec<(String, Option<&Row>)> {
    let ret = returns(r);
    if scalar(ret).is_some() {
        vec![(types(ret), None)]
    } else {
        rows(ret).map(|p| (arg_type(p), Some(p))).collect()
    }
}
fn arg_type(r: &Row) -> String {
    let t = types(r.get("type"));
    if t == "table" {
        let fields: Vec<_> = children(r)
            .filter_map(|p| {
                let n = scalar(p.get("name")).filter(|s| ident(s))?;
                Some(format!(
                    "{n}{}: {}",
                    if optional(p) { "?" } else { "" },
                    arg_type(p)
                ))
            })
            .collect();
        if !fields.is_empty() {
            return format!("{{ {} }}", fields.join(", "));
        }
    }
    if t == "function" {
        let ret: Vec<_> = ret_types(r).into_iter().map(|(t, _)| t).collect();
        if r.contains_key("parameters") || !ret.is_empty() {
            let args: Vec<_> = params(r)
                .into_iter()
                .map(|(n, o, p)| format!("{n}{o}: {}", arg_type(p)))
                .collect();
            return format!(
                "fun({}){}{}",
                args.join(", "),
                if ret.is_empty() { "" } else { ": " },
                ret.join(", ")
            );
        }
    }
    t
}

struct Lua {
    out: String,
    tables: HashSet<String>,
}
impl Lua {
    fn line(&mut self, s: &str) -> Result<()> {
        ensure!(
            self.out.len() + s.len() < MAX_BYTES,
            "script_api output too large"
        );
        self.out.push('\n');
        self.out.push_str(s);
        Ok(())
    }
    fn docs(&mut self, r: &Row, path: &mut String) -> Result<()> {
        for p in children(r) {
            if let Some(n) = scalar(p.get("name")).filter(|s| ident(s)) {
                let mark = path.len();
                path.push('.');
                path.push_str(n);
                if !desc(p).is_empty() {
                    self.line(&format!("--- `{path}`: {}", oneline(desc(p))))?
                }
                self.docs(p, path)?;
                path.truncate(mark);
            }
        }
        Ok(())
    }
    fn emit(&mut self, r: &Row, prefix: &str) -> Result<()> {
        let Some(name) = scalar(r.get("name"))
            .filter(|n| n.len() <= 1024 && n.split('.').count() <= 65 && n.split('.').all(ident))
        else {
            return Ok(());
        };
        let path = format!("{prefix}{name}");
        for (i, _) in name.match_indices('.') {
            let parent = &path[..prefix.len() + i];
            if !self.tables.contains(parent) {
                self.line(&format!("{parent} = {{}}"))?;
                self.line("")?;
                self.tables.insert(parent.to_owned());
            }
        }
        for doc in std::iter::once(desc(r)).chain(rows(r.get("examples")).map(desc)) {
            // Never allow raw CR (also a Lua line terminator) inside a comment.
            for line in doc.replace("\r\n", "\n").split_terminator([
                '\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}',
                '\u{2029}',
            ]) {
                self.line(&format!("--- {line}"))?
            }
        }
        let kind = r.get("type");
        let inferred = (kind.is_none() && r.contains_key("members")).then_some("table");
        match scalar(kind).or(inferred) {
            Some("table") => {
                self.line(&format!("{path} = {{}}"))?;
                self.line("")?;
                self.tables.insert(path.clone());
                let prefix = format!("{path}.");
                for p in rows(r.get("members")) {
                    self.emit(p, &prefix)?
                }
            }
            Some("message") => {
                self.line(&format!("---@class {path}"))?;
                for (n, o, p) in params(r) {
                    self.line(&format!("---@field {n}{o} {}{}", arg_type(p), note(p)))?
                }
                self.line("")?
            }
            Some("function") => {
                let args = params(r);
                for (n, _, p) in &args {
                    self.docs(p, &mut n.clone())?
                }
                for p in rows(returns(r)) {
                    self.docs(
                        p,
                        &mut scalar(p.get("name"))
                            .filter(|s| ident(s))
                            .unwrap_or("return")
                            .to_owned(),
                    )?
                }
                let mut names = vec![];
                for (n, o, p) in args {
                    self.line(&format!("---@param {n}{o} {}{}", arg_type(p), note(p)))?;
                    names.push(n)
                }
                for (t, p) in ret_types(r) {
                    let name = p
                        .and_then(|p| scalar(p.get("name")))
                        .filter(|s| ident(s))
                        .map(|n| format!(" {n}"))
                        .unwrap_or_default();
                    self.line(&format!(
                        "---@return {t}{name}{}",
                        p.map(note).unwrap_or_default()
                    ))?
                }
                self.line(&format!("function {path}({}) end", names.join(", ")))?;
                self.line("")?
            }
            _ => {
                self.line(&format!("---@type {}", types(kind)))?;
                self.line(&format!("{path} = nil"))?;
                self.line("")?
            }
        }
        Ok(())
    }
}
pub fn convert(text: &str) -> Result<String> {
    ensure!(text.len() <= MAX_BYTES, "script_api input too large");
    let mut shapes = vec![];
    let mut remaining = MAX_BYTES;
    Survey {
        shapes: &mut shapes,
        bytes: &mut remaining,
        depth: 0,
    }
    .deserialize(serde_yaml_ng::Deserializer::from_str(text))?;
    if shapes.is_empty() {
        return Ok("---@meta\n".into());
    }
    if !matches!(shapes.first(), Some(Shape::List)) {
        bail!("expected a script_api list")
    }
    let root = Load {
        shapes: shapes.iter(),
        bytes: MAX_BYTES,
    }
    .deserialize(serde_yaml_ng::Deserializer::from_str(text))?;
    let mut lua = Lua {
        out: "---@meta\n".into(),
        tables: HashSet::new(),
    };
    for r in rows(Some(&root)) {
        lua.emit(r, "")?
    }
    Ok(lua.out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_api() {
        let source = r#"- name: net
  type: table
  desc: |-
    First line.
    Second line.
  members:
  - name: client
    type: table
    members:
    - {name: port, type: int}
    - name: open
      type: function
      parameters:
      - {name: host, type: [string, hash], desc: 'Name: or ID'}
      - {name: '[retry]', type: bool}
      returns:
      - {name: ok, type: boolean, desc: Success}
      - {name: err, type: string|nil}
      examples:
      - desc: net.client.open('localhost')
"#;
        assert_eq!(
            convert(source).unwrap(),
            r#"---@meta

--- First line.
--- Second line.
net = {}

net.client = {}

---@type integer
net.client.port = nil

--- net.client.open('localhost')
---@param host string|hash # Name: or ID
---@param retry? boolean
---@return boolean ok # Success
---@return string|nil err
function net.client.open(host, retry) end
"#
        )
    }
    #[test]
    fn nested_arguments() {
        let s = convert(
            r#"
- name: spine.play
  type: function
  parameters:
  - name: options
    type: table
    optional: true
    members: [{name: rate, type: float, desc: Playback speed}]
  - name: callback
    type: function
    parameters: [{name: who, type: url}]
    returns: [{type: boolean}]
  return: [{name: id, type: hash}]
"#,
        )
        .unwrap();
        for line in [
            "spine = {}",
            "--- `options.rate`: Playback speed",
            "---@param options? { rate: number }",
            "---@param callback fun(who: url): boolean",
            "---@return hash id",
        ] {
            assert!(s.lines().any(|l| l == line), "{s}");
        }
    }
    #[test]
    fn safe_lua() {
        let s = convert(
            r#"
- {name: 'f(); do_something()', type: function}
- name: ok
  type: function
  parameters: [{name: end}, {name: arg1}, {name: '...'}]
  desc: |-
    documentation
    do_something()
"#,
        )
        .unwrap();
        assert!(!s.contains("f();"));
        assert!(s.contains("--- do_something()"));
        assert!(s.contains("function ok(arg1, arg2, ...) end"));
        let s =
            convert("- {name: ok, desc: \"line\\rexecute()\", type: 'int; execute()'}").unwrap();
        assert!(s.contains("--- line\n--- execute()\n---@type any"));
    }
    #[test]
    fn anchors_messages_and_scalar_spelling() {
        let s=convert("- name: packet\n  type: message\n  parameters: [{name: on, type: string, desc: Flag}]\n- {name: yes, type: &type vector3}\n- {name: no, type: *type}\n- {name: null, type: TRUE, desc: 0xFF}").unwrap();
        assert!(s.contains("---@field on string # Flag"));
        assert_eq!(s.matches("---@type vector3").count(), 2);
        for line in [
            "yes = nil",
            "no = nil",
            "--- 0xFF",
            "---@type TRUE",
            "null = nil",
        ] {
            assert!(s.lines().any(|l| l == line));
        }
    }
    #[test]
    fn empty_and_malformed() {
        assert_eq!(convert("  # empty").unwrap(), "---@meta\n");
        assert_eq!(
            convert("-\n- {name: good}").unwrap(),
            "---@meta\n\n---@type any\ngood = nil\n"
        );
        for s in [
            "- [unfinished",
            "members: []",
            "&cycle [*cycle]",
            "null",
            "[]\n---\n[]",
        ] {
            assert!(convert(s).is_err(), "{s}");
        }
    }
    #[test]
    fn depth_and_alias_limits() {
        let deep = format!("{}1{}", "[".repeat(101), "]".repeat(101));
        assert!(convert(&deep).is_err());
        let mut bomb = "- &a0 [x]\n".to_owned();
        for i in 1..19 {
            bomb.push_str(&format!("- &a{i} [*a{0}, *a{0}]\n", i - 1));
        }
        assert!(convert(&bomb).is_err());
    }
}
