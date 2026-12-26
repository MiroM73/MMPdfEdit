//! The appearance of a stamp outside of a document (#135): a form XObject with what it draws, kept
//! as a tree of its own so that it can travel between documents and through XFDF. It comes from
//! strangers (the other side of an exchange file) as well as from our own documents, so one list of
//! what may be in it applies on both ways in: everything else (actions, scripts, layers, links to
//! other files, the structure of the document it came from) is left out.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::pdf::stream_filters;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

/// How deep the objects of a form are nested.
pub const MAX_DEPTH: usize = 16;
/// How many objects a form may have.
pub const MAX_NODES: usize = 50_000;
/// How many bytes (streams, strings and names, as many times as they are used) a form may hold.
pub const MAX_BYTES: usize = 32 * 1024 * 1024;

/// The entries of a dictionary.
pub type Dict = BTreeMap<Vec<u8>, Node>;

/// An object of a form: streams stand in place instead of being referred to.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// A simple object: never an array, dictionary, stream or reference.
    Plain(Object),
    Array(Vec<Node>),
    Dict(Dict),
    /// The dictionary (without `/Length`) and the bytes as stored (still filtered).
    Stream(Dict, Arc<Vec<u8>>),
}

/// The keys a form XObject may have.
const FORM_KEYS: [&[u8]; 9] = [
    b"Type",
    b"Subtype",
    b"FormType",
    b"BBox",
    b"Matrix",
    b"Resources",
    b"Group",
    b"Filter",
    b"DecodeParms",
];
/// The keys an image XObject may have.
const IMAGE_KEYS: [&[u8]; 16] = [
    b"Type",
    b"Subtype",
    b"Width",
    b"Height",
    b"ColorSpace",
    b"BitsPerComponent",
    b"Decode",
    b"Interpolate",
    b"ImageMask",
    b"Mask",
    b"SMask",
    b"SMaskInData",
    b"Matte",
    b"Intent",
    b"Filter",
    b"DecodeParms",
];
/// The categories of `/Resources` that are kept (no `/Properties`: a layer refers to its document).
const RESOURCE_KEYS: [&[u8]; 7] = [
    b"ExtGState",
    b"ColorSpace",
    b"Pattern",
    b"Shading",
    b"XObject",
    b"Font",
    b"ProcSet",
];
/// What no dictionary below a form keeps: actions, scripts, metadata, layers, the structure and
/// the neighbours of the document it comes from, and links to files (`/F` of a stream is an
/// external file).
const REFUSED_KEYS: [&[u8]; 17] = [
    b"AA",
    b"A",
    b"JS",
    b"Metadata",
    b"PieceInfo",
    b"LastModified",
    b"OC",
    b"StructParent",
    b"StructParents",
    b"Parent",
    b"OPI",
    b"Ref",
    b"PS",
    b"F",
    b"FFilter",
    b"FDecodeParms",
    b"AF",
];

/// The entries below a form that are dictionaries from chosen names to objects: the glyphs of a
/// Type 3 font and the colours of a DeviceN space. (The categories of `/Resources` are too.)
const NAME_KEYS: [&[u8]; 2] = [b"CharProcs", b"Colorants"];

/// The appearance of a stamp: a form XObject.
#[derive(Clone, Debug, PartialEq)]
pub struct StampForm {
    dict: Dict,
    data: Arc<Vec<u8>>,
    /// The bytes it holds (for the cost of an undo step).
    cost: usize,
}

/// What a value of the tree stands for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ctx {
    Form,
    Image,
    /// Anything: the kind of a stream is told by its `/Subtype`.
    Any,
    /// A dictionary from names to anything.
    Names,
}

/// What a dictionary is checked against.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Form,
    Image,
    Other,
    /// The keys are names somebody chose (fonts, glyphs, colours), not entries with a meaning.
    Names,
}

/// Too large, too deep, or too many objects.
struct Stop;

struct Take<'a> {
    doc: &'a Document,
    nodes: usize,
    bytes: usize,
    /// The objects being read, from the form down (a reference back into it is a cycle).
    chain: Vec<ObjectId>,
    streams: HashMap<ObjectId, Arc<Vec<u8>>>,
}

fn null() -> Node {
    Node::Plain(Object::Null)
}

fn is_null(node: &Node) -> bool {
    matches!(node, Node::Plain(Object::Null))
}

fn name_is(dict: &Dictionary, key: &[u8], value: &[u8]) -> bool {
    dict.get(key).and_then(Object::as_name).ok() == Some(value)
}

impl<'a> Take<'a> {
    fn spend(&mut self, bytes: usize) -> Result<(), Stop> {
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes > MAX_BYTES {
            return Err(Stop);
        }
        Ok(())
    }

    fn count(&mut self, depth: usize) -> Result<(), Stop> {
        self.nodes += 1;
        if self.nodes > MAX_NODES || depth > MAX_DEPTH {
            return Err(Stop);
        }
        Ok(())
    }

    /// The object a value stands for, one reference followed.
    fn target(&self, object: &'a Object) -> Option<(&'a Object, Option<ObjectId>)> {
        match object {
            Object::Reference(id) => match self.doc.get_object(*id).ok()? {
                Object::Reference(_) => None,
                found => Some((found, Some(*id))),
            },
            other => Some((other, None)),
        }
    }

    fn node(&mut self, object: &'a Object, ctx: Ctx, depth: usize) -> Result<Node, Stop> {
        self.count(depth)?;
        // Content of a protected file that was decrypted wrong is not copied.
        if let Object::Reference(id) = object
            && !stream_filters::read_right(self.doc, *id)
        {
            return Err(Stop);
        }
        let Some((target, id)) = self.target(object) else {
            return Ok(null());
        };
        if let Some(id) = id {
            if self.chain.contains(&id) {
                return Ok(null());
            }
            self.chain.push(id);
        }
        let node = self.direct(target, id, ctx, depth);
        if id.is_some() {
            self.chain.pop();
        }
        node
    }

    fn direct(
        &mut self,
        object: &'a Object,
        id: Option<ObjectId>,
        ctx: Ctx,
        depth: usize,
    ) -> Result<Node, Stop> {
        Ok(match object {
            Object::Null | Object::Reference(_) => null(),
            Object::Boolean(_) | Object::Integer(_) => Node::Plain(object.clone()),
            Object::Real(v) if v.is_finite() => Node::Plain(object.clone()),
            Object::Real(_) => null(),
            Object::Name(bytes) | Object::String(bytes, _) => {
                self.spend(bytes.len())?;
                Node::Plain(object.clone())
            }
            Object::Array(items) => {
                let mut out = Vec::with_capacity(items.len().min(64));
                for item in items {
                    out.push(self.node(item, Ctx::Any, depth + 1)?);
                }
                Node::Array(out)
            }
            Object::Dictionary(dict) => {
                // The neighbours of the document are not part of an appearance.
                if [&b"Page"[..], b"Pages", b"Catalog"]
                    .iter()
                    .any(|t| name_is(dict, b"Type", t))
                {
                    return Ok(null());
                }
                let kind = match ctx {
                    Ctx::Names => Kind::Names,
                    _ => Kind::Other,
                };
                Node::Dict(self.dict(dict, kind, false, depth)?)
            }
            Object::Stream(stream) => self.stream(stream, id, ctx, depth)?,
        })
    }

    fn stream(
        &mut self,
        stream: &'a Stream,
        id: Option<ObjectId>,
        ctx: Ctx,
        depth: usize,
    ) -> Result<Node, Stop> {
        let kind = match ctx {
            Ctx::Form => Kind::Form,
            Ctx::Image => Kind::Image,
            Ctx::Any if name_is(&stream.dict, b"Subtype", b"Form") => Kind::Form,
            Ctx::Any if name_is(&stream.dict, b"Subtype", b"Image") => Kind::Image,
            Ctx::Any | Ctx::Names => Kind::Other,
        };
        let dict = self.dict(&stream.dict, kind, true, depth)?;
        self.spend(stream.content.len())?;
        let data = match id {
            Some(id) => self
                .streams
                .entry(id)
                .or_insert_with(|| Arc::new(stream.content.clone()))
                .clone(),
            None => Arc::new(stream.content.clone()),
        };
        Ok(Node::Stream(dict, data))
    }

    fn dict(
        &mut self,
        dict: &'a Dictionary,
        kind: Kind,
        is_stream: bool,
        depth: usize,
    ) -> Result<Dict, Stop> {
        let mut out = Dict::new();
        for (key, value) in dict.iter() {
            let key = key.as_slice();
            if is_stream && key == b"Length" {
                continue;
            }
            let allowed = match kind {
                Kind::Form => FORM_KEYS.contains(&key),
                Kind::Image => IMAGE_KEYS.contains(&key),
                Kind::Other | Kind::Names => true,
            };
            if !allowed || (kind != Kind::Names && REFUSED_KEYS.contains(&key)) {
                continue;
            }
            let node = if kind == Kind::Names {
                self.node(value, Ctx::Any, depth + 1)?
            } else if NAME_KEYS.contains(&key) {
                self.node(value, Ctx::Names, depth + 1)?
            } else if key == b"Resources" {
                self.resources(value, depth + 1)?
            } else if kind == Kind::Image && (key == b"SMask" || key == b"Mask") {
                self.node(value, Ctx::Image, depth + 1)?
            } else {
                self.node(value, Ctx::Any, depth + 1)?
            };
            if !is_null(&node) {
                out.insert(key.to_vec(), node);
            }
        }
        Ok(out)
    }

    /// `/Resources`: the categories that are kept, with only forms and images as XObjects.
    fn resources(&mut self, object: &'a Object, depth: usize) -> Result<Node, Stop> {
        self.count(depth)?;
        let Some((Object::Dictionary(dict), id)) = self.target(object) else {
            return Ok(null());
        };
        if let Some(id) = id {
            if self.chain.contains(&id) {
                return Ok(null());
            }
            self.chain.push(id);
        }
        let mut out = Dict::new();
        let mut result = Ok(());
        for (key, value) in dict.iter() {
            if !RESOURCE_KEYS.contains(&key.as_slice()) {
                continue;
            }
            let node = if key == b"XObject" {
                self.xobjects(value, depth + 1)
            } else {
                self.node(value, Ctx::Names, depth + 1)
            };
            match node {
                Ok(node) if !is_null(&node) => {
                    out.insert(key.clone(), node);
                }
                Ok(_) => {}
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        if id.is_some() {
            self.chain.pop();
        }
        result.map(|()| Node::Dict(out))
    }

    fn xobjects(&mut self, object: &'a Object, depth: usize) -> Result<Node, Stop> {
        self.count(depth)?;
        let Some((Object::Dictionary(dict), id)) = self.target(object) else {
            return Ok(null());
        };
        if let Some(id) = id {
            if self.chain.contains(&id) {
                return Ok(null());
            }
            self.chain.push(id);
        }
        let mut out = Dict::new();
        let mut result = Ok(());
        for (name, value) in dict.iter() {
            let ctx = match self.target(value) {
                Some((Object::Stream(s), _)) if name_is(&s.dict, b"Subtype", b"Form") => Ctx::Form,
                Some((Object::Stream(s), _)) if name_is(&s.dict, b"Subtype", b"Image") => {
                    Ctx::Image
                }
                // Anything else (PostScript, a missing object) is not drawn by an appearance.
                _ => continue,
            };
            match self.node(value, ctx, depth + 1) {
                Ok(node) if !is_null(&node) => {
                    out.insert(name.clone(), node);
                }
                Ok(_) => {}
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        if id.is_some() {
            self.chain.pop();
        }
        result.map(|()| Node::Dict(out))
    }
}

fn number(node: &Node) -> Option<f64> {
    match node {
        Node::Plain(Object::Integer(v)) => Some(*v as f64),
        Node::Plain(Object::Real(v)) if v.is_finite() => Some(*v),
        _ => None,
    }
}

fn numbers(node: &Node) -> Option<Vec<f64>> {
    match node {
        Node::Array(items) => items.iter().map(number).collect(),
        _ => None,
    }
}

impl StampForm {
    /// The form `id` of `doc` with everything it draws with, or `None` when it is not a form with a
    /// box, or has more than the limits allow.
    pub fn take(doc: &Document, id: ObjectId) -> Option<StampForm> {
        let Ok(Object::Stream(root)) = doc.get_object(id) else {
            return None;
        };
        let mut take = Take {
            doc,
            nodes: 0,
            bytes: 0,
            chain: vec![id],
            streams: HashMap::new(),
        };
        if !stream_filters::read_right(doc, id) {
            return None;
        }
        let node = take.stream(root, Some(id), Ctx::Form, 0).ok()?;
        Self::from_node(node)
    }

    /// A form that has a `/BBox` of a size (and a usable `/Matrix`, else none).
    fn from_node(node: Node) -> Option<StampForm> {
        let Node::Stream(mut dict, data) = node else {
            return None;
        };
        if !matches!(dict.get(&b"Subtype"[..]), Some(Node::Plain(Object::Name(n))) if n == b"Form")
        {
            return None;
        }
        let bbox = numbers(dict.get(&b"BBox"[..])?)?;
        let &[x0, y0, x1, y1] = &bbox[..] else {
            return None;
        };
        if !((x1 - x0).abs() > 1e-6 && (y1 - y0).abs() > 1e-6 && bbox.iter().all(|v| v.abs() < 1e7))
        {
            return None;
        }
        if let Some(matrix) = dict.get(&b"Matrix"[..]) {
            let usable = numbers(matrix).is_some_and(|m| {
                m.len() == 6
                    && m.iter().all(|v| v.abs() < 1e7)
                    && (m[0] * m[3] - m[1] * m[2]).abs() > 1e-9
            });
            if !usable {
                dict.remove(&b"Matrix"[..]);
            }
        }
        dict.insert(
            b"Type".to_vec(),
            Node::Plain(Object::Name(b"XObject".to_vec())),
        );
        let cost = cost_of(&Node::Stream(dict.clone(), data.clone()));
        Some(StampForm { dict, data, cost })
    }

    /// The form that is drawn in the box of a stamp we turned (#132): when this is the form that
    /// `stamp_ap::wrap` made (one XObject, `Orig`), the form inside it.
    pub fn inner(&self) -> Option<StampForm> {
        let Some(Node::Dict(resources)) = self.dict.get(&b"Resources"[..]) else {
            return None;
        };
        let Some(Node::Dict(xobjects)) = resources.get(&b"XObject"[..]) else {
            return None;
        };
        if xobjects.len() != 1 {
            return None;
        }
        let node @ Node::Stream(..) = xobjects.get(&b"Orig"[..])? else {
            return None;
        };
        Self::from_node(node.clone())
    }

    /// The dictionary and the bytes as stored.
    pub fn parts(&self) -> (&Dict, &Arc<Vec<u8>>) {
        (&self.dict, &self.data)
    }

    /// How many bytes it holds.
    pub fn bytes(&self) -> usize {
        self.cost
    }

    /// Whether a stream of the form names a crypt filter of the file it was taken from.
    pub fn names_protection(&self) -> bool {
        streams_of(&Node::Stream(self.dict.clone(), self.data.clone()))
            .into_iter()
            .any(|dict| {
                let entries: Dict = [&b"Filter"[..], b"DecodeParms"]
                    .into_iter()
                    .filter_map(|key| Some((key.to_vec(), dict.get(key)?.clone())))
                    .collect();
                // These hold no streams, so nothing is added to the document.
                let entries = dictionary(&entries, &mut Document::new(), &mut Vec::new());
                stream_filters::names_protection(&entries, &|_| None)
            })
    }

    /// Adds the form and what it uses to `doc`; a stream used twice is written once.
    pub fn add_to(&self, doc: &mut Document) -> ObjectId {
        let mut seen = Vec::new();
        let root = Node::Stream(self.dict.clone(), self.data.clone());
        match put(&root, doc, &mut seen) {
            Object::Reference(id) => id,
            // A stream is always put as an object.
            _ => unreachable!("a stream is an object of its own"),
        }
    }
}

/// The dictionaries of `node` and of the streams below it that are streams.
fn streams_of(node: &Node) -> Vec<&Dict> {
    let mut found = Vec::new();
    let mut queue = vec![node];
    while let Some(node) = queue.pop() {
        match node {
            Node::Plain(_) => {}
            Node::Array(items) => queue.extend(items),
            Node::Dict(dict) => queue.extend(dict.values()),
            Node::Stream(dict, _) => {
                found.push(dict);
                queue.extend(dict.values());
            }
        }
    }
    found
}

fn cost_of(node: &Node) -> usize {
    match node {
        Node::Plain(Object::Name(b) | Object::String(b, _)) => b.len(),
        Node::Plain(_) => 0,
        Node::Array(items) => items.iter().map(cost_of).sum(),
        Node::Dict(dict) => dict.values().map(cost_of).sum(),
        Node::Stream(dict, data) => data.len() + dict.values().map(cost_of).sum::<usize>(),
    }
}

type Seen<'n> = Vec<(&'n Arc<Vec<u8>>, &'n Dict, ObjectId)>;

fn put<'n>(node: &'n Node, doc: &mut Document, seen: &mut Seen<'n>) -> Object {
    match node {
        Node::Plain(object) => object.clone(),
        Node::Array(items) => Object::Array(items.iter().map(|n| put(n, doc, seen)).collect()),
        Node::Dict(dict) => Object::Dictionary(dictionary(dict, doc, seen)),
        Node::Stream(dict, data) => {
            if let Some(&(_, _, id)) = seen
                .iter()
                .find(|(other, d, _)| Arc::ptr_eq(other, data) && *d == dict)
            {
                return Object::Reference(id);
            }
            let mut stream = Stream::new(dictionary(dict, doc, seen), data.to_vec());
            // The protection of the file it comes from is not that of `doc`.
            stream_filters::detach_dict(&mut stream.dict);
            // As stored: it has its own filter.
            stream.allows_compression = false;
            let id = doc.add_object(stream);
            seen.push((data, dict, id));
            Object::Reference(id)
        }
    }
}

fn dictionary<'n>(dict: &'n Dict, doc: &mut Document, seen: &mut Seen<'n>) -> Dictionary {
    let mut out = Dictionary::new();
    for (key, value) in dict {
        out.set(key.clone(), put(value, doc, seen));
    }
    out
}
