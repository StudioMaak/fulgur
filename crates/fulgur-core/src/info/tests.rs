use super::*;
use lopdf::{Stream, dictionary};

/// A PDF with the attachments `names`, each with its name as content, in a
/// name tree of two levels.
fn pdf(names: &[&str]) -> Vec<u8> {
    let mut document = Document::with_version("1.7");
    let mut entries = Vec::new();
    let mut files = Vec::new();
    for name in names {
        let content = if *name == ATTACHMENT_NAME {
            RenderInfo::new(Vec::new()).to_json().unwrap()
        } else {
            (*name).to_owned()
        };
        let stream = document.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
        let file = document.add_object(dictionary! {
            "Type" => "Filespec",
            "F" => Object::string_literal(*name),
            "EF" => dictionary! { "F" => stream, "UF" => stream },
        });
        entries.extend([Object::string_literal(*name), file.into()]);
        files.push(file.into());
    }
    let leaf = document.add_object(dictionary! { "Names" => entries });
    let pages = document.add_object(dictionary! {
        "Type" => "Pages", "Kids" => Vec::<Object>::new(), "Count" => 0,
    });
    let catalog = document.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages,
        "Names" => dictionary! { "EmbeddedFiles" => dictionary! { "Kids" => vec![leaf.into()] } },
        "AF" => files,
    });
    document.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    document.save_to(&mut bytes).unwrap();
    bytes
}

#[test]
fn json_round_trips() {
    let mut info = RenderInfo::new(vec![PageInfo {
        number: 1,
        width: 595.28,
        height: 841.89,
        margin: MarginInfo {
            top: 1.0,
            right: 2.0,
            bottom: 3.0,
            left: 4.0,
        },
        ..Default::default()
    }]);
    info.warnings.push(Warning {
        kind: WarningKind::MissingCharacter,
        message: "x".into(),
        pages: vec![1],
        url: None,
    });
    let json = info.to_json().unwrap();
    assert!(json.contains("\"missing-character\""), "{json}");
    assert_eq!(serde_json::from_str::<RenderInfo>(&json).unwrap(), info);
}

#[test]
fn a_kind_from_a_later_version_is_read_as_other() {
    let kind: WarningKind = serde_json::from_str("\"something-new\"").unwrap();
    assert_eq!(kind, WarningKind::Other);
}

#[test]
fn only_the_render_information_is_removed() {
    let bytes = pdf(&["invoice.xml", ATTACHMENT_NAME]);
    assert!(read_embedded(&bytes).unwrap().is_some());
    let clean = remove_embedded(&bytes).unwrap().unwrap();
    assert_eq!(read_embedded(&clean).unwrap(), None);
    assert!(!clean.windows(10).any(|bytes| bytes == b"page_count"));
    let document = Document::load_mem(&clean).unwrap();
    let associated = document.catalog().unwrap().get(b"AF").unwrap();
    assert_eq!(associated.as_array().unwrap().len(), 1);
    assert!(clean.windows(11).any(|bytes| bytes == b"invoice.xml"));
}

#[test]
fn a_pdf_without_information_has_nothing_to_remove() {
    for names in [&[][..], &["invoice.xml"]] {
        let bytes = pdf(names);
        assert_eq!(read_embedded(&bytes).unwrap(), None);
        assert_eq!(remove_embedded(&bytes).unwrap(), None);
    }
}

#[test]
fn input_that_is_no_pdf_is_an_error() {
    assert!(read_embedded(b"no").is_err());
    assert!(remove_embedded(b"no").is_err());
}

/// `pdf` with `change` applied to it.
fn changed(names: &[&str], change: impl FnOnce(&mut Document)) -> Vec<u8> {
    let mut document = Document::load_mem(&pdf(names)).unwrap();
    change(&mut document);
    let mut bytes = Vec::new();
    document.save_to(&mut bytes).unwrap();
    bytes
}

fn catalog_id(document: &Document) -> ObjectId {
    document
        .trailer
        .get(b"Root")
        .unwrap()
        .as_reference()
        .unwrap()
}

#[test]
fn a_file_that_is_no_longer_listed_is_removed() {
    let bytes = changed(&[ATTACHMENT_NAME], |document| {
        let catalog = catalog_id(document);
        let catalog = document.get_dictionary_mut(catalog).unwrap();
        catalog.remove(b"Names");
        catalog.remove(b"AF");
    });
    assert!(bytes.windows(10).any(|bytes| bytes == b"page_count"));
    let clean = remove_embedded(&bytes).unwrap().unwrap();
    assert!(!clean.windows(10).any(|bytes| bytes == b"page_count"));
}

#[test]
fn content_that_nothing_refers_to_is_removed() {
    let bytes = changed(&[ATTACHMENT_NAME], |document| {
        let earlier = Stream::new(Dictionary::new(), b"earlier page_count".to_vec());
        document.add_object(earlier);
    });
    let clean = remove_embedded(&bytes).unwrap().unwrap();
    assert!(!clean.windows(10).any(|bytes| bytes == b"page_count"));
}

#[test]
fn a_name_in_utf_16_is_recognised() {
    let name: Vec<u8> = std::iter::once(0xFEFF)
        .chain(ATTACHMENT_NAME.encode_utf16())
        .flat_map(u16::to_be_bytes)
        .collect();
    let name = Object::string_literal(name);
    let bytes = changed(&["a.xml", ATTACHMENT_NAME, "z.xml"], |document| {
        for object in document.objects.values_mut() {
            if let Object::Dictionary(dictionary) = object {
                if let Ok(Object::Array(names)) = dictionary.get_mut(b"Names") {
                    names[2] = name.clone();
                } else if dictionary.get(b"F").is_ok_and(is_render_info_name) {
                    dictionary.set("F", name.clone());
                }
            }
        }
    });
    assert!(read_embedded(&bytes).unwrap().is_some());
    let clean = remove_embedded(&bytes).unwrap().unwrap();
    let document = Document::load_mem(&clean).unwrap();
    let names: Vec<_> = name_tree(&document)
        .into_iter()
        .map(|(name, _)| lopdf::decode_text_string(&name).unwrap())
        .collect();
    assert_eq!(names, ["a.xml", "z.xml"]);
}

#[test]
fn a_name_tree_that_contains_itself_ends() {
    let bytes = changed(&[ATTACHMENT_NAME], |document| {
        let node = document.new_object_id();
        let kids = vec![node.into(), node.into()];
        document.set_object(node, dictionary! { "Kids" => kids });
        let catalog = catalog_id(document);
        let names = dictionary! { "EmbeddedFiles" => node };
        document
            .get_dictionary_mut(catalog)
            .unwrap()
            .set("Names", names);
    });
    assert_eq!(read_embedded(&bytes).unwrap(), None);
}

#[test]
fn a_signed_pdf_is_refused() {
    let bytes = changed(&[ATTACHMENT_NAME], |document| {
        let signature = document.add_object(dictionary! {
            "ByteRange" => vec![0.into(), 1.into(), 2.into(), 3.into()],
            "Contents" => Object::string_literal("signature"),
        });
        let catalog = catalog_id(document);
        document
            .get_dictionary_mut(catalog)
            .unwrap()
            .set("Perms", signature);
    });
    assert!(read_embedded(&bytes).unwrap().is_some());
    assert!(remove_embedded(&bytes).is_err());
}

#[test]
fn a_later_format_is_refused_and_missing_fields_are_empty() {
    let info: RenderInfo = serde_json::from_str("{\"version\":1,\"links\":[{}]}").unwrap();
    assert_eq!((info.links.len(), info.pages.len()), (1, 0));
    let bytes = changed(&[ATTACHMENT_NAME], |document| {
        for object in document.objects.values_mut() {
            if let Object::Stream(stream) = object {
                stream.set_content(b"{\"version\":2}".to_vec());
            }
        }
    });
    let error = read_embedded(&bytes).unwrap_err().to_string();
    assert!(error.contains("version 2"), "{error}");
}
