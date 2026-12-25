//! The enveloped XML signature that ePorezi accepts, and the purpose of the
//! document that gets it.
//!
//! The form of the signature comes from eKarta
//! (<https://github.com/vladbabic/ekarta>) and the way to tell a login from a
//! tax form comes from epoxy (<https://github.com/semyon2105/epoxy>). Both
//! have the MIT License; see `THIRD_PARTY.md`.

use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::{
    GeneralPurpose, NO_PAD_INDIFFERENT, STANDARD, STANDARD_NO_PAD,
};
use libxml::parser::{Parser, ParserOptions};
use libxml::tree::c14n::{CanonicalizationMode, CanonicalizationOptions};
use libxml::tree::{Document, Namespace, Node, NodeType, SaveOptions};
use sha2::{Digest, Sha256};
use x509_parser::prelude::{FromDer, X509Certificate};

use crate::{Failed, Purpose, name};

/// A tax form with many employees has a few megabytes.
const MAX_XML_BYTES: usize = 10 * 1024 * 1024;

const MAX_FORM_NAME_CHARS: usize = 100;
const MAX_TIMESTAMP_CHARS: usize = 40;
const MAX_PREFIX_BYTES: usize = 4;
/// The namespace of the Tax Administration. The root of a login or of a tax
/// form has this one or none.
const PORTAL_NAMESPACE: &str = "http://pid.purs.gov.rs";
/// XML Schema uses this one for hints to a validator.
const XSI_NAMESPACE: &str = "http://www.w3.org/2001/XMLSchema-instance";

const NAMESPACE: &str = "http://www.w3.org/2000/09/xmldsig#";
const C14N: &str = "http://www.w3.org/TR/2001/REC-xml-c14n-20010315";
const ENVELOPED: &str = "http://www.w3.org/2000/09/xmldsig#enveloped-signature";
const SHA256: &str = "http://www.w3.org/2001/04/xmlenc#sha256";
const RSA_SHA256: &str = "http://www.w3.org/2001/04/xmldsig-more#rsa-sha256";
/// Java writes this declaration, directly followed by the document.
const DECLARATION: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="no"?>"#;

/// The page can send Base64 with or without padding and with line breaks.
pub(crate) fn decode_base64(text: &str) -> Result<Vec<u8>, Failed> {
    let compact: Vec<u8> = text
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    GeneralPurpose::new(&base64::alphabet::STANDARD, NO_PAD_INDIFFERENT)
        .decode(compact)
        .map_err(|_| Failed)
}

/// The output of the protocol has no padding.
pub(crate) fn encode_base64(bytes: &[u8]) -> String {
    STANDARD_NO_PAD.encode(bytes)
}

/// A parsed document from the web page.
pub(crate) struct Xml(Document);

impl Xml {
    /// Refuses a DOCTYPE, and thus all entity tricks. Uses no network. Reads
    /// the bytes as UTF-8, also when the declaration says something else.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, Failed> {
        if bytes.len() > MAX_XML_BYTES {
            return Err(Failed);
        }
        let text = std::str::from_utf8(bytes).map_err(|_| Failed)?;
        // A DOCTYPE has no other spelling. In a comment it is refused too.
        if text.contains("<!DOCTYPE") {
            return Err(Failed);
        }
        let options = ParserOptions {
            recover: false,
            no_error: true,
            no_warning: true,
            no_net: true,
            encoding: Some("utf-8"),
            ..ParserOptions::default()
        };
        let document = Parser::default()
            .parse_string_with_options(text, options)
            .map_err(|_| Failed)?;
        if !document.is_well_formed() || !document.is_ns_valid() {
            return Err(Failed);
        }
        Ok(Self(document))
    }

    /// The purpose of the document, and the XML that the dialog can show. Both
    /// come from the bytes that the signature covers.
    pub(crate) fn describe(&self) -> Result<(Purpose, String), Failed> {
        let root = self.0.get_root_element().ok_or(Failed)?;
        let canonical = self.canonical()?;
        let purpose = if is_login(&canonical) {
            Purpose::Login
        } else {
            tax_form_name(&root).map_or(Purpose::Unknown, |name| Purpose::TaxForm { name })
        };
        Ok((purpose, visible(&canonical)))
    }

    /// The canonical form of the whole document.
    fn canonical(&self) -> Result<String, Failed> {
        self.0.canonicalize(c14n(), None).map_err(|()| Failed)
    }

    /// Adds the signature as the last child of the root, without the value of
    /// the signature. An earlier signature stays and is part of the digest.
    pub(crate) fn prepare(self, certificate: &[u8]) -> Result<Draft, Failed> {
        let (_, parsed) = X509Certificate::from_der(certificate).map_err(|_| Failed)?;
        // The enveloped transform removes the new signature only, so this is
        // the digest of the document as it is now.
        let digest = Sha256::digest(self.canonical()?);

        let mut root = self.0.get_root_element().ok_or(Failed)?;
        let mut signature = child(&mut root, "Signature")?;
        let namespace = Namespace::new("", NAMESPACE, &mut signature).map_err(|_| Failed)?;
        signature.set_namespace(&namespace).map_err(|_| Failed)?;

        // The children get the namespace of their parent.
        let mut signed_info = child(&mut signature, "SignedInfo")?;
        algorithm(&mut signed_info, "CanonicalizationMethod", C14N)?;
        algorithm(&mut signed_info, "SignatureMethod", RSA_SHA256)?;
        let mut reference = child(&mut signed_info, "Reference")?;
        reference.set_attribute("URI", "").map_err(|_| Failed)?;
        let mut transforms = child(&mut reference, "Transforms")?;
        algorithm(&mut transforms, "Transform", ENVELOPED)?;
        algorithm(&mut reference, "DigestMethod", SHA256)?;
        text(&mut reference, "DigestValue", &STANDARD.encode(digest))?;

        let value = child(&mut signature, "SignatureValue")?;

        let mut key_info = child(&mut signature, "KeyInfo")?;
        let mut data = child(&mut key_info, "X509Data")?;
        // With padding: without it the login fails for some certificates.
        text(&mut data, "X509Certificate", &STANDARD.encode(certificate))?;
        let mut issuer = child(&mut data, "X509IssuerSerial")?;
        text(
            &mut issuer,
            "X509IssuerName",
            &name::rfc2253(parsed.issuer()),
        )?;
        text(&mut issuer, "X509SerialNumber", &parsed.serial.to_string())?;
        text(&mut data, "X509SubjectName", &name::java(parsed.subject()))?;

        // Inclusive canonicalization in the context of the document: the
        // namespaces of the root are part of the signed bytes.
        let canonical = signed_info.canonicalize(c14n()).map_err(|()| Failed)?;
        let digest = Sha256::digest(canonical).into();
        Ok(Draft {
            xml: self,
            value,
            digest,
        })
    }
}

/// A document that waits for its signature.
pub(crate) struct Draft {
    xml: Xml,
    value: Node,
    /// What the private key signs.
    pub(crate) digest: [u8; 32],
}

impl Draft {
    /// The signed document as UTF-8.
    pub(crate) fn finish(mut self, signature: &[u8]) -> Result<Vec<u8>, Failed> {
        self.value
            .append_text(&STANDARD.encode(signature))
            .map_err(|_| Failed)?;
        let options = SaveOptions {
            no_declaration: true,
            ..SaveOptions::default()
        };
        let body = self.xml.0.to_string_with_options(options);
        let body = body.trim_matches('\n');
        if body.is_empty() {
            return Err(Failed);
        }
        Ok(format!("{DECLARATION}{body}").into_bytes())
    }
}

/// Inclusive Canonical XML 1.0 without comments.
fn c14n() -> CanonicalizationOptions {
    CanonicalizationOptions {
        mode: CanonicalizationMode::Canonical1_0,
        ..CanonicalizationOptions::default()
    }
}

/// The canonical form of a login is one pattern: the root, with no namespace or
/// with a prefix for the portal namespace, one `timestamp` and white space.
/// Each other byte that the signature would cover makes the document no login.
/// No public document shows a login in full. The names are those that epoxy
/// reads.
fn is_login(canonical: &str) -> bool {
    let parts = || {
        let (start, rest) = canonical.strip_prefix('<')?.split_once('>')?;
        let name = start.split(' ').next()?;
        let expected = match name.strip_suffix(":envelopaEPrijave") {
            // A prefix is signed text too. A short one, such as `ns1`, says nothing.
            Some(prefix) if prefix.len() > MAX_PREFIX_BYTES => return None,
            Some(prefix) => format!("{name} xmlns:{prefix}=\"{PORTAL_NAMESPACE}\""),
            None => "envelopaEPrijave".to_owned(),
        };
        let rest = rest
            .trim_start_matches(is_space)
            .strip_prefix("<timestamp>")?;
        let (time, rest) = rest.split_once("</timestamp>")?;
        let end = rest.trim_start_matches(is_space).strip_prefix("</")?;
        Some(start == expected && end.strip_suffix('>') == Some(name) && is_timestamp(time))
    };
    parts() == Some(true)
}

/// The name of a tax form with the exact header. The content of a form is free.
fn tax_form_name(root: &Node) -> Option<String> {
    let namespace = root.get_namespace().map(|namespace| namespace.get_href());
    if root.get_name() != "envelopaEPrijave"
        || namespace.is_some_and(|uri| !uri.is_empty() && uri != PORTAL_NAMESPACE)
        || !has_normal_declarations(root)
        // The signature also covers an instruction outside of the root.
        || has_instruction(root.get_prev_sibling(), Node::get_prev_sibling)
        || has_instruction(root.get_next_sibling(), Node::get_next_sibling)
    {
        return None;
    }
    let children = elements(root)?;
    let header = elements(only(&children, "deklaracijaZaglavlje")?)?;
    form_name(&text_only(only(&header, "xmlPath")?)?)
}

/// A declaration is signed too, and its address can be any text.
fn has_normal_declarations(node: &Node) -> bool {
    node.get_namespace_declarations().iter().all(|namespace| {
        let uri = namespace.get_href();
        uri.is_empty() || uri == PORTAL_NAMESPACE || uri == XSI_NAMESPACE
    })
}

fn has_instruction(first: Option<Node>, next: fn(&Node) -> Option<Node>) -> bool {
    std::iter::successors(first, next).any(|node| node.get_type() == Some(NodeType::PiNode))
}

/// The child elements, when there is nothing else that the signature covers,
/// except white space.
fn elements(node: &Node) -> Option<Vec<Node>> {
    let mut elements = Vec::new();
    for child in node.get_child_nodes() {
        match child.get_type()? {
            NodeType::ElementNode => elements.push(child),
            NodeType::CommentNode => {}
            NodeType::TextNode | NodeType::CDataSectionNode
                if child.get_content().chars().all(is_space) => {}
            _ => return None,
        }
    }
    Some(elements)
}

/// The text of an element that has no attribute and no markup.
fn text_only(node: &Node) -> Option<String> {
    let text = node.get_child_nodes().iter().all(|child| {
        matches!(
            child.get_type(),
            Some(NodeType::TextNode | NodeType::CDataSectionNode | NodeType::CommentNode)
        )
    });
    (text && node.get_attributes().is_empty()).then(|| node.get_content())
}

/// The one element with this local name, without a namespace and without an
/// unexpected declaration. A second one in any namespace makes the document
/// ambiguous.
fn only<'a>(elements: &'a [Node], name: &str) -> Option<&'a Node> {
    let mut named = elements.iter().filter(|element| element.get_name() == name);
    let first = named.next()?;
    let plain = first
        .get_namespace()
        .is_none_or(|namespace| namespace.get_href().is_empty());
    (named.next().is_none() && plain && has_normal_declarations(first)).then_some(first)
}

fn is_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\r' | '\n')
}

/// Digits, or an ISO 8601 date with time.
fn is_timestamp(text: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    if text.len() > MAX_TIMESTAMP_CHARS {
        return false;
    }
    if digits(text) {
        return true;
    }
    let Some((date_time, mut zone)) = text.split_at_checked(19) else {
        return false;
    };
    if let Some(fraction) = zone.strip_prefix('.') {
        zone = fraction.trim_start_matches(|c: char| c.is_ascii_digit());
        if zone.len() == fraction.len() {
            return false;
        }
    }
    let offset = zone
        .strip_prefix(['+', '-'])
        .is_some_and(|offset| has_shape(offset, "00:00") || has_shape(offset, "0000"));
    has_shape(date_time, "0000-00-00T00:00:00") && (zone.is_empty() || zone == "Z" || offset)
}

/// Each `0` of the shape is one digit, each other character is itself.
fn has_shape(text: &str, shape: &str) -> bool {
    text.len() == shape.len()
        && text.bytes().zip(shape.bytes()).all(|(byte, expected)| {
            if expected == b'0' {
                byte.is_ascii_digit()
            } else {
                byte == expected
            }
        })
}

fn child(parent: &mut Node, name: &str) -> Result<Node, Failed> {
    parent.new_child(None, name).map_err(|_| Failed)
}

fn algorithm(parent: &mut Node, name: &str, uri: &str) -> Result<(), Failed> {
    child(parent, name)?
        .set_attribute("Algorithm", uri)
        .map_err(|_| Failed)
}

fn text(parent: &mut Node, name: &str, content: &str) -> Result<(), Failed> {
    child(parent, name)?
        .append_text(content)
        .map_err(|_| Failed)
}

/// Characters that are not visible or that change the direction of text.
fn is_deceptive(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{AD}'
                | '\u{61C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{E0000}'..='\u{E007F}'
        )
}

/// The name, when the user can see all of it. A list of the permitted
/// characters, because many others show as blank.
fn form_name(text: &str) -> Option<String> {
    // Latin with the Serbian letters, and Cyrillic.
    let word = |c: char| {
        c.is_ascii_digit()
            || c.is_alphabetic()
                && matches!(c, 'A'..='Z' | 'a'..='z' | '\u{C0}'..='\u{24F}' | '\u{400}'..='\u{4FF}')
    };
    let name = text.trim_matches(is_space);
    let shown = name.chars().count() <= MAX_FORM_NAME_CHARS
        && name.chars().any(word)
        && name.chars().all(|c| word(c) || " -_./:()".contains(c));
    shown.then(|| name.to_owned())
}

/// Keeps line breaks and tabs and makes other deceptive characters visible.
fn visible(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for character in text.chars() {
        if is_deceptive(character) && !matches!(character, '\n' | '\t') {
            // Writing to a String cannot fail.
            let _ = write!(result, "&#x{:X};", u32::from(character));
        } else {
            result.push(character);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use std::sync::LazyLock;

    use proptest::prelude::*;
    use steel_card::{Card, DocumentKind};
    use steel_virtual_card::{Scenario, VirtualCard};

    use super::*;

    static CERTIFICATE: LazyLock<Vec<u8>> = LazyLock::new(|| {
        let mut card = Card::new(VirtualCard::new(
            DocumentKind::IdentityCard,
            Scenario::Normal,
        ));
        card.certificates().unwrap().list.remove(0).der
    });

    /// What a verifier reads from the output is what was digested.
    fn assert_digests_survive_serialization(bytes: &[u8]) {
        let Ok(document) = Xml::parse(bytes) else {
            return;
        };
        // A relative namespace has no canonical form.
        let Ok(before) = document.canonical() else {
            return;
        };
        let draft = document.prepare(&CERTIFICATE).unwrap();
        let signed_info_digest = draft.digest;
        let signed = draft.finish(&[0; 256]).unwrap();

        let again = Xml::parse(&signed).unwrap();
        let root = again.0.get_root_element().unwrap();
        let mut signature = root.get_child_elements().pop().unwrap();
        let mut signed_info = signature.get_child_elements().remove(0);
        let canonical = signed_info.canonicalize(c14n()).unwrap();
        assert_eq!(
            <[u8; 32]>::from(Sha256::digest(&canonical)),
            signed_info_digest
        );
        let digest = STANDARD.encode(Sha256::digest(&before));
        assert!(canonical.contains(&format!("<DigestValue>{digest}</DigestValue>")));
        signature.unlink();
        assert_eq!(again.canonical().unwrap(), before);
    }

    fn purpose(xml: &str) -> Result<Purpose, Failed> {
        Ok(Xml::parse(xml.as_bytes())?.describe()?.0)
    }

    fn shown(xml: &str) -> String {
        Xml::parse(xml.as_bytes()).unwrap().describe().unwrap().1
    }

    fn tax_form(name: &str) -> Purpose {
        Purpose::TaxForm { name: name.into() }
    }

    fn is_unknown(xml: &str) -> bool {
        purpose(xml) == Ok(Purpose::Unknown)
    }

    fn envelope(content: &str) -> String {
        format!("<envelopaEPrijave>{content}</envelopaEPrijave>")
    }

    fn form(header: &str) -> String {
        envelope(&format!(
            "<deklaracijaZaglavlje>{header}</deklaracijaZaglavlje>"
        ))
    }

    #[test]
    fn a_login_has_only_a_timestamp() {
        for xml in [
            envelope("<timestamp>1798196400</timestamp>"),
            envelope(" <!-- c -->\r\n\t<timestamp><!-- c -->1</timestamp>\n"),
            r#"<?xml version="1.0"?><!-- c --><p:envelopaEPrijave
               xmlns:p="http://pid.purs.gov.rs"><timestamp>1</timestamp></p:envelopaEPrijave>"#
                .to_owned(),
        ] {
            assert_eq!(purpose(&xml), Ok(Purpose::Login), "{xml}");
        }
    }

    #[test]
    fn a_login_with_anything_more_is_unknown() {
        let time = "<timestamp>1</timestamp>";
        for content in [
            "<timestamp>1</timestamp><transfer/>",
            "<timestamp>1</timestamp><timestamp>2</timestamp>",
            "<timestamp>1</timestamp>I give my house away",
            "<timestamp>1</timestamp><![CDATA[x]]>",
            "<timestamp>1</timestamp><?do it?>",
            "<timestamp>I give my house away</timestamp>",
            "<timestamp><amount>1</amount></timestamp>",
            "<timestamp note='x'>1</timestamp>",
            "<timestamp xmlns='urn:a'>1</timestamp>",
            "<timestamp xmlns:note='urn:accept:contract'>1</timestamp>",
            "<timestamp xmlns:p='http://pid.purs.gov.rs'>1</timestamp><a/>",
            "<timestamp>11111111111111111111111111111111111111111</timestamp>",
            "<other>1</other>",
            "",
        ] {
            assert!(is_unknown(&envelope(content)), "{content}");
        }
        for xml in [
            format!("<envelopaEPrijave note='x'>{time}</envelopaEPrijave>"),
            format!("<envelopaEPrijave xmlns:note='urn:accept:contract'>{time}</envelopaEPrijave>"),
            format!("<envelopaEPrijave xmlns='http://pid.purs.gov.rs'>{time}</envelopaEPrijave>"),
            format!("<envelopaEPrijave xmlns='urn:a'>{time}</envelopaEPrijave>"),
            format!("<p:envelopaEPrijave xmlns:p='urn:a'>{time}</p:envelopaEPrijave>"),
            format!(
                "<I_accept:envelopaEPrijave xmlns:I_accept='http://pid.purs.gov.rs'>{time}\
                 </I_accept:envelopaEPrijave>"
            ),
            format!("<other>{time}</other>"),
            format!("<a>{}</a>", envelope(time)),
            format!("<?before it?>{}", envelope(time)),
            format!("{}<?after it?>", envelope(time)),
        ] {
            assert!(is_unknown(&xml), "{xml}");
        }
    }

    #[test]
    fn a_timestamp_is_digits_or_a_date_with_time() {
        let login = |time: &str| envelope(&format!("<timestamp>{time}</timestamp>"));
        for time in [
            "1798196400",
            "2026-12-25T10:00:00",
            "2026-12-25T10:00:00Z",
            "2026-12-25T10:00:00.123+01:00",
            "2026-12-25T10:00:00-0100",
        ] {
            assert_eq!(purpose(&login(time)), Ok(Purpose::Login), "{time}");
        }
        for time in [
            "",
            "ZZ++",
            " 1",
            "-1",
            "1.5",
            "2026-12-25",
            "2026-12-25 10:00:00",
            "2026-12-25T10:00",
            "2026-12-25T10:00:00.",
            "2026-12-25T10:00:00+1",
            "2026-12-25T10:00:00ZZ",
            "2026-12-25T10:00:0ћ",
        ] {
            assert!(is_unknown(&login(time)), "{time:?}");
        }
        assert!(is_unknown(&envelope("<timestamp/>")));
    }

    #[test]
    fn a_tax_form_has_its_path_as_the_name() {
        for xml in [
            form("<xmlPath>PP-OPO</xmlPath>"),
            form("\n <period>1</period>\n <xmlPath>\n  <![CDATA[PP-OPO]]>\n </xmlPath>\n"),
            r#"<ns1:envelopaEPrijave xmlns:ns1="http://pid.purs.gov.rs" version="1"
               xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
               <timestamp>1</timestamp>
               <deklaracijaZaglavlje><xmlPath>PP-OPO</xmlPath></deklaracijaZaglavlje>
               <ns1:body note="x"><xmlPath>not the name</xmlPath>free text</ns1:body>
               </ns1:envelopaEPrijave>"#
                .to_owned(),
        ] {
            assert_eq!(purpose(&xml), Ok(tax_form("PP-OPO")), "{xml}");
        }
    }

    #[test]
    fn an_ambiguous_tax_form_is_unknown() {
        let header = "<deklaracijaZaglavlje><xmlPath>A</xmlPath></deklaracijaZaglavlje>";
        for header in [
            "",
            "<xmlPath> </xmlPath>",
            "<xmlPath>A</xmlPath><xmlPath>B</xmlPath>",
            "<xmlPath>A</xmlPath><p:xmlPath xmlns:p='urn:a'>B</p:xmlPath>",
            "<xmlPath>A<hidden>B</hidden></xmlPath>",
            "<xmlPath>A<?b c?></xmlPath>",
            "<xmlPath nil='true'>A</xmlPath>",
            "<xmlPath xmlns='urn:a'>A</xmlPath>",
            "<xmlPath>A</xmlPath>text",
            "<inner><xmlPath>A</xmlPath></inner>",
        ] {
            assert!(is_unknown(&form(header)), "{header}");
        }
        for content in [
            format!("{header}{header}"),
            format!("{header}<deklaracijaZaglavlje xmlns='urn:a'/>"),
            format!("{header}text"),
            "<deklaracijaZaglavlje xmlns='urn:a'><xmlPath>A</xmlPath></deklaracijaZaglavlje>"
                .to_owned(),
            format!("<body>{header}</body>"),
        ] {
            assert!(is_unknown(&envelope(&content)), "{content}");
        }
        assert!(is_unknown(&format!("<other>{header}</other>")));
    }

    #[test]
    fn a_tax_form_with_more_around_its_name_is_unknown() {
        let header = "<deklaracijaZaglavlje><xmlPath>A</xmlPath></deklaracijaZaglavlje>";
        let note = "xmlns:note='urn:accept:contract'";
        for xml in [
            format!("<?accept contract?>{}", envelope(header)),
            format!("{}<?accept contract?>", envelope(header)),
            format!("<envelopaEPrijave {note}>{header}</envelopaEPrijave>"),
            envelope(&format!(
                "<deklaracijaZaglavlje {note}><xmlPath>A</xmlPath></deklaracijaZaglavlje>"
            )),
            form(&format!("<xmlPath {note}>A</xmlPath>")),
        ] {
            assert!(is_unknown(&xml), "{xml}");
        }
    }

    #[test]
    fn debug_output_has_no_form_name() {
        assert_eq!(format!("{:?}", tax_form("Petar 0101990710006")), "TaxForm");
    }

    /// A name that the user cannot see in full is not a name.
    #[test]
    fn a_form_name_cannot_deceive() {
        for name in [
            "PP\u{202E}OPO",
            "PP\u{200B}OPO",
            "PP\nOPO",
            "PP&#13;OPO",
            "\u{2800}",
            "PP\u{2800}OPO",
            "\u{3164}",
            "\u{115F}",
            "PP\u{A0}OPO",
            "-./()",
            "PP!",
        ] {
            assert!(
                is_unknown(&form(&format!("<xmlPath>{name}</xmlPath>"))),
                "{name:?}"
            );
        }
        for name in ["ППДГ-3Р", "ПП ОПО", "Šđčćž/ĐŽ (a_b.c):2", "7"] {
            let xml = form(&format!("<xmlPath>{name}</xmlPath>"));
            assert_eq!(purpose(&xml), Ok(tax_form(name)));
        }
        let longest = "Ж".repeat(MAX_FORM_NAME_CHARS);
        let xml = form(&format!("<xmlPath>{longest}</xmlPath>"));
        assert_eq!(purpose(&xml), Ok(tax_form(&longest)));
        assert!(is_unknown(&form(&format!("<xmlPath>{longest}Ж</xmlPath>"))));
    }

    #[test]
    fn an_unknown_document_shows_what_is_signed() {
        let xml = shown("<a b='2' a='1'><!-- hidden -->x&#x202E;y\n\t&#13;</a>");
        assert_eq!(xml, "<a a=\"1\" b=\"2\">x&#x202E;y\n\t&#xD;</a>");
    }

    #[test]
    fn unsafe_documents_are_refused() {
        let entity = r#"<!DOCTYPE a [<!ENTITY e SYSTEM "file:///etc/hostname">]><a>&e;</a>"#;
        for xml in [
            entity.as_bytes(),
            b"<!DOCTYPE a><a/>",
            b"",
            b"text",
            b"<a>",
            b"<a></b>",
            b"<a>&undefined;</a>",
            b"<p:a/>",
            b"<a>\0</a>",
            b"<a>\xFF</a>",
            b"<a/><b/>",
        ] {
            assert!(Xml::parse(xml).is_err(), "{}", String::from_utf8_lossy(xml));
        }
        let large = format!("<a>{}</a>", " ".repeat(MAX_XML_BYTES));
        assert!(Xml::parse(large.as_bytes()).is_err());
        let deep = format!("{}{}", "<a>".repeat(100_000), "</a>".repeat(100_000));
        assert!(Xml::parse(deep.as_bytes()).is_err());
    }

    /// Another encoding could hide a DOCTYPE from the check.
    #[test]
    fn the_declared_encoding_does_not_change_how_the_bytes_are_read() {
        let utf7 = b"<?xml version=\"1.0\" encoding=\"UTF-7\"?>+ADw-!DOCTYPE a+AD4-<a/>";
        assert!(Xml::parse(utf7).is_err());
        let latin = "<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><a>ć</a>";
        assert_eq!(shown(latin), "<a>ć</a>");
    }

    #[test]
    fn base64_is_lenient() {
        for text in ["PGEvPg==", "PGEvPg", "PGEv\r\n Pg="] {
            assert_eq!(decode_base64(text), Ok(b"<a/>".to_vec()), "{text:?}");
        }
        assert_eq!(decode_base64("not base64!"), Err(Failed));
        assert_eq!(encode_base64(b"<a/>"), "PGEvPg");
    }

    proptest! {
        #[test]
        fn never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..300)) {
            let _ = decode_base64(&String::from_utf8_lossy(&bytes));
            if let Ok(xml) = Xml::parse(&bytes) {
                let _ = xml.describe();
                let _ = xml.prepare(&bytes);
            }
        }

        #[test]
        fn markup_never_panics(
            parts in proptest::collection::vec(
                proptest::sample::select(vec![
                    "<envelopaEPrijave>", "</envelopaEPrijave>", "<deklaracijaZaglavlje>",
                    "</deklaracijaZaglavlje>", "<xmlPath>", "</xmlPath>", "<timestamp/>",
                    "<a xmlns='urn:a'>", "</a>", "<p:b xmlns:p='r'/>", "<!--c-->", "<?pi d?>",
                    "<![CDATA[", "]]>", "&amp;", "&#13;", "&x;", "\r\n", "ć", "\u{202E}",
                    " xml:lang='sr'", "<?xml version='1.1'?>",
                ]),
                0..12,
            )
        ) {
            let text = parts.concat();
            if let Ok(xml) = Xml::parse(text.as_bytes()) {
                let _ = xml.describe();
            }
            assert_digests_survive_serialization(text.as_bytes());
        }

        /// Text and attribute values with the characters that a serializer
        /// could change.
        #[test]
        fn any_content_keeps_its_digests(
            text in "[ -~\t\n\r\u{85}\u{A0}\u{2028}ćЖ\u{1F600}]{0,40}",
            value in "[ -~\t\n\r\u{85}\u{A0}\u{2028}ćЖ\u{1F600}]{0,40}",
        ) {
            let escape = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;");
            // As references the white space stays, and as characters the
            // parser normalizes it. Both forms must work.
            let references = |s: &str| {
                escape(s).replace('\r', "&#13;").replace('\n', "&#10;").replace('\t', "&#9;")
            };
            for (text, value) in [(escape(&text), escape(&value)), (references(&text), references(&value))] {
                let text = text.replace('>', "&gt;");
                assert_digests_survive_serialization(format!("<r a=\"{value}\">{text}<e/></r>").as_bytes());
            }
        }
    }
}
