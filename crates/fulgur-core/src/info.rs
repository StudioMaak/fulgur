//! What a render produced, for the program that asked for it: page sizes,
//! element positions, headings, links and problems.
//!
//! A backend returns a [`RenderInfo`] next to the PDF, in a [`RenderOutput`].
//! It serializes to JSON, and [`InfoOptions::embed`] puts that JSON in the PDF
//! as an attachment, for a later step that only gets the file. [`read_embedded`]
//! reads it back and [`remove_embedded`] takes it out before the PDF is handed
//! on.
//!
//! Lengths and positions are in PDF points from the top-left corner of the page, with `y`
//! growing downwards, before any `/Rotate` of the page. Pages count from 1.

use crate::{Error, Result};
use lopdf::{Dictionary, Document, Object, ObjectId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The name of the attachment that holds the JSON in a PDF.
pub const ATTACHMENT_NAME: &str = "fulgur-render-info.json";

/// The version of the JSON format. It changes when a field is removed or
/// changes meaning, not when one is added.
pub const FORMAT_VERSION: u32 = 1;

/// The most bytes any stream of a PDF that is read may decompress to. More
/// than `inspect` allows: the information on a long document is one stream.
const MAX_STREAM_BYTES: usize = 64 * 1024 * 1024;

/// A rendered PDF and what is known about it.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct RenderOutput {
    /// The PDF file.
    pub pdf: Vec<u8>,
    /// What the render produced.
    pub info: RenderInfo,
}

impl RenderOutput {
    /// `pdf` with its `info`.
    pub fn new(pdf: Vec<u8>, info: RenderInfo) -> Self {
        Self { pdf, info }
    }
}

/// How to return the render information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct InfoOptions {
    /// Attach the information to the PDF as JSON. Everyone who gets the PDF
    /// can then read it, and warnings can hold file paths: see
    /// [`remove_embedded`].
    pub embed: bool,
}

impl InfoOptions {
    /// Return the information without changing the PDF.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set [`Self::embed`].
    #[must_use]
    pub fn embed(mut self, embed: bool) -> Self {
        self.embed = embed;
        self
    }
}

/// What a render produced.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct RenderInfo {
    /// [`FORMAT_VERSION`] of the fulgur that wrote it.
    pub version: u32,
    /// The number of pages.
    pub page_count: u32,
    /// The pages in order.
    pub pages: Vec<PageInfo>,
    /// The elements with an `id` that are on a page, in document order. An
    /// element in a running header or footer is not one of them.
    pub elements: Vec<ElementInfo>,
    /// The headings in document order, as they would be bookmarks.
    pub headings: Vec<HeadingInfo>,
    /// The links by page.
    pub links: Vec<LinkInfo>,
    /// Problems that did not stop the render.
    pub warnings: Vec<Warning>,
}

impl RenderInfo {
    /// Information about `pages`, with nothing else in it yet.
    pub fn new(pages: Vec<PageInfo>) -> Self {
        Self {
            version: FORMAT_VERSION,
            page_count: u32::try_from(pages.len()).unwrap_or(u32::MAX),
            pages,
            elements: Vec::new(),
            headings: Vec::new(),
            links: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// The information as indented JSON.
    ///
    /// # Errors
    /// Returns an error when serialization fails.
    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string_pretty(self)
            .map_err(|error| Error::Other(format!("writing render information: {error}")))
    }
}

/// One page.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct PageInfo {
    /// The page number, from 1.
    pub number: u32,
    /// The page name (CSS `page`), if the page has one.
    pub name: Option<String>,
    /// The width of the page.
    pub width: f32,
    /// The height of the page.
    pub height: f32,
    /// The page margins.
    pub margin: MarginInfo,
    /// How far the page is turned clockwise for display: 0, 90, 180 or 270
    /// degrees. Sizes and positions are those before the turn.
    pub rotation: u32,
}

/// The margins of a page.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct MarginInfo {
    /// The top margin.
    pub top: f32,
    /// The right margin.
    pub right: f32,
    /// The bottom margin.
    pub bottom: f32,
    /// The left margin.
    pub left: f32,
}

/// A rectangle on a page.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct Area {
    /// The page number, from 1.
    pub page: u32,
    /// The left edge.
    pub x: f32,
    /// The top edge.
    pub y: f32,
    /// The width.
    pub width: f32,
    /// The height.
    pub height: f32,
}

/// Where an element with an `id` is.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct ElementInfo {
    /// The `id` of the element.
    pub id: String,
    /// The page it starts on, where a link to it goes.
    pub page: u32,
    /// The horizontal position a link to it goes to.
    pub x: f32,
    /// The vertical position a link to it goes to.
    pub y: f32,
    /// Its boxes: more than one when it continues on a next page. The
    /// bounding rectangle of a box that is rotated or skewed.
    pub areas: Vec<Area>,
}

/// A heading.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct HeadingInfo {
    /// The level: 1 for `h1`, unless CSS `bookmark-level` says otherwise.
    pub level: i32,
    /// The text, or the CSS `bookmark-label`.
    pub text: String,
    /// The `id` of the heading element.
    pub id: Option<String>,
    /// The page it is on.
    pub page: u32,
    /// The left edge.
    pub x: f32,
    /// The top edge.
    pub y: f32,
}

/// A link on a page.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct LinkInfo {
    /// The absolute URL, or `#` and the name of the target for a link inside
    /// the document.
    pub href: String,
    /// The page a link inside the document goes to, `None` when the document
    /// has no such target. Always `None` for other URLs.
    pub target_page: Option<u32>,
    /// The clickable rectangles.
    pub areas: Vec<Area>,
}

/// A problem that did not stop the render.
#[derive(Debug, Clone, PartialEq, Default, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct Warning {
    /// What kind of problem it is.
    pub kind: WarningKind,
    /// A description for people. Its wording can change.
    pub message: String,
    /// The pages it is on, when known. A problem with one element has all the
    /// pages of that element.
    pub pages: Vec<u32>,
    /// The resource it is about.
    pub url: Option<String>,
}

/// The kind of a [`Warning`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum WarningKind {
    /// No font has the character, so the PDF shows an empty box or nothing.
    /// Text in SVG images is not checked.
    MissingCharacter,
    /// An image could not be loaded or read.
    ImageNotLoaded,
    /// A stylesheet, font or other resource could not be loaded or read.
    ResourceNotLoaded,
    /// Text that is in the document but not in the PDF.
    TextNotDrawn,
    /// `counter(pages)` may show a wrong total: the document changes that
    /// counter, or the right total changes the number of pages.
    PageTotalUnsettled,
    /// Something is drawn or placed other than asked.
    Layout,
    /// The HTML has a mistake that the parser repaired.
    Html,
    /// A link to a place in the document that does not exist.
    LinkTargetMissing,
    /// Any other problem.
    #[default]
    #[serde(other)]
    Other,
}

/// The render information attached to `pdf`, `None` when it has none.
///
/// # Errors
/// Returns an error when the PDF or the JSON in it cannot be read, or when a
/// later version of fulgur wrote it in a format this one does not know.
pub fn read_embedded(pdf: &[u8]) -> Result<Option<RenderInfo>> {
    let document = load(pdf)?;
    let attached = name_tree(&document)
        .into_iter()
        .find(|(name, file)| is_render_info(&document, Some(name), file));
    let Some((_, file)) = attached else {
        return Ok(None);
    };
    let stream = content_ids(&document, &file)
        .into_iter()
        .find_map(|id| document.get_object(id).ok()?.as_stream().ok())
        .ok_or_else(|| pdf_error("the attachment has no content"))?;
    let json = stream
        .get_plain_content_with_limit(MAX_STREAM_BYTES)
        .map_err(|error| pdf_error(&error))?;
    let info: RenderInfo = serde_json::from_slice(&json)
        .map_err(|error| Error::Other(format!("reading render information: {error}")))?;
    if info.version > FORMAT_VERSION {
        return Err(Error::Other(format!(
            "the render information has format version {}, and this fulgur reads up to {FORMAT_VERSION}",
            info.version
        )));
    }
    Ok(Some(info))
}

/// `pdf` without its attached render information, `None` when it has none.
/// Other attachments stay.
///
/// The file is written anew from the objects that are still in use, so
/// neither the information nor an earlier version of it is left in the file.
///
/// # Errors
/// Returns an error when the PDF cannot be read or written, and for a PDF
/// that is encrypted or signed: writing it anew would drop the encryption or
/// break the signature.
pub fn remove_embedded(pdf: &[u8]) -> Result<Option<Vec<u8>>> {
    let mut document = load(pdf)?;
    if document.was_encrypted() || document.is_encrypted() {
        return Err(Error::Other(
            "render information cannot be removed from an encrypted PDF".into(),
        ));
    }
    let mut kept = Vec::new();
    let mut removed = BTreeSet::new();
    let mut found = false;
    let mut remove = |file: &Object| {
        found = true;
        removed.extend(content_ids(&document, file));
        removed.extend(file.as_reference().ok());
    };
    for (name, file) in name_tree(&document) {
        if is_render_info(&document, Some(&name), &file) {
            remove(&file);
        } else {
            kept.extend([name, file]);
        }
    }
    // A program that took the attachment out of the name tree can have left
    // the file in the PDF.
    for id in document.objects.keys() {
        let file = Object::Reference(*id);
        if is_render_info(&document, None, &file) {
            remove(&file);
        }
    }
    let name = ATTACHMENT_NAME.as_bytes();
    if !found && !pdf.windows(name.len()).any(|bytes| bytes == name) {
        return Ok(None);
    }
    if document.objects.values().any(is_signature) {
        return Err(Error::Other(
            "render information cannot be removed from a signed PDF".into(),
        ));
    }

    set_name_tree(&mut document, kept)?;
    // `/AF` lists the files that belong to the document or a part of it.
    let direct = |file: &Object| file.as_dict().is_ok_and(file_name_is_render_info);
    let gone =
        |file: &Object| direct(file) || file.as_reference().is_ok_and(|id| removed.contains(&id));
    for object in document.objects.values_mut() {
        match object {
            Object::Array(array) => array.retain(|item| !gone(item)),
            Object::Dictionary(dictionary) => retain_associated(dictionary, &gone),
            Object::Stream(stream) => retain_associated(&mut stream.dict, &gone),
            _ => {}
        }
    }
    for id in &removed {
        document.objects.remove(id);
    }
    document.prune_objects();
    document.max_id = document.objects.keys().map(|id| id.0).max().unwrap_or(0);
    let mut out = Vec::with_capacity(pdf.len());
    document.save_to(&mut out)?;
    Ok(Some(out))
}

fn load(pdf: &[u8]) -> Result<Document> {
    let options = lopdf::LoadOptions::with_max_decompressed_size(MAX_STREAM_BYTES);
    Document::load_mem_with_options(pdf, options).map_err(|error| pdf_error(&error))
}

fn pdf_error(error: &(impl std::fmt::Display + ?Sized)) -> Error {
    Error::Other(format!("reading PDF: {error}"))
}

/// The dictionary `object` is or refers to.
fn dictionary<'a>(document: &'a Document, object: &'a Object) -> Option<&'a Dictionary> {
    document.dereference(object).ok()?.1.as_dict().ok()
}

/// The names and files of the attachments of `document`, in order.
fn name_tree(document: &Document) -> Vec<(Object, Object)> {
    let mut pairs = Vec::new();
    let root = document
        .catalog()
        .ok()
        .and_then(|catalog| dictionary(document, catalog.get(b"Names").ok()?))
        .and_then(|names| names.get(b"EmbeddedFiles").ok());
    let mut seen = BTreeSet::new();
    let mut pending: Vec<&Object> = root.into_iter().collect();
    while let Some(node) = pending.pop() {
        // A tree can refer to its own nodes. One made of nested direct
        // objects ends by itself.
        if node.as_reference().is_ok_and(|id| !seen.insert(id)) {
            continue;
        }
        let Some(node) = dictionary(document, node) else {
            continue;
        };
        let array = |key: &[u8]| {
            let (_, object) = document.dereference(node.get(key).ok()?).ok()?;
            object.as_array().ok()
        };
        for pair in array(b"Names").map_or(&[][..], Vec::as_slice).chunks(2) {
            if let [name, file] = pair {
                pairs.push((name.clone(), file.clone()));
            }
        }
        pending.extend(array(b"Kids").into_iter().flatten().rev());
    }
    pairs
}

/// Make `names` the attachments of `document`: names and files in turn.
fn set_name_tree(document: &mut Document, names: Vec<Object>) -> Result<()> {
    let catalog = document.catalog_mut().map_err(|error| pdf_error(&error))?;
    let trees = match catalog.get(b"Names") {
        Ok(Object::Reference(id)) => {
            let id = *id;
            document.get_dictionary_mut(id)
        }
        _ => document
            .catalog_mut()
            .and_then(|catalog| catalog.get_mut(b"Names"))
            .and_then(Object::as_dict_mut),
    };
    let Ok(trees) = trees else {
        return Ok(());
    };
    if names.is_empty() {
        trees.remove(b"EmbeddedFiles");
    } else {
        let mut tree = Dictionary::new();
        tree.set("Names", names);
        trees.set("EmbeddedFiles", tree);
    }
    Ok(())
}

/// Whether the attachment `file`, listed as `name`, is render information.
fn is_render_info(document: &Document, name: Option<&Object>, file: &Object) -> bool {
    name.is_some_and(is_render_info_name)
        || dictionary(document, file).is_some_and(file_name_is_render_info)
}

fn file_name_is_render_info(file: &Dictionary) -> bool {
    file.has(b"EF")
        && [&b"UF"[..], b"F"]
            .into_iter()
            .any(|key| file.get(key).is_ok_and(is_render_info_name))
}

fn is_render_info_name(name: &Object) -> bool {
    lopdf::decode_text_string(name).is_ok_and(|name| name == ATTACHMENT_NAME)
}

/// The streams with the content of the attachment `file`.
fn content_ids(document: &Document, file: &Object) -> BTreeSet<ObjectId> {
    dictionary(document, file)
        .and_then(|file| dictionary(document, file.get(b"EF").ok()?))
        .into_iter()
        .flat_map(Dictionary::iter)
        .filter_map(|(_, stream)| stream.as_reference().ok())
        .collect()
}

/// Whether `object` is a filled-in signature.
fn is_signature(object: &Object) -> bool {
    object
        .as_dict()
        .is_ok_and(|dictionary| dictionary.has(b"ByteRange") && dictionary.has(b"Contents"))
}

/// Take the files `gone` accepts out of the `/AF` array of `dictionary`.
fn retain_associated(dictionary: &mut Dictionary, gone: &impl Fn(&Object) -> bool) {
    if let Ok(Object::Array(files)) = dictionary.get_mut(b"AF") {
        files.retain(|file| !gone(file));
        if files.is_empty() {
            dictionary.remove(b"AF");
        }
    }
}

#[cfg(test)]
mod tests;
