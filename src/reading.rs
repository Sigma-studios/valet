//! What a message reads as. A message can be in several pieces: text, a
//! photo, more text (Apple Mail), or HTML with a mailing list's lines added
//! below it. All of them are read, in order, not just the first.

use std::collections::HashSet;

use mail_parser::{Encoding, Message, MessagePart, MimeHeaders, PartType};

/// The message as text (its HTML pieces, as text).
pub fn text(m: &Message) -> String {
    let mut out = String::new();
    for t in (0..m.text_body.len()).filter_map(|i| m.body_text(i)) {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&t);
    }
    out
}

/// The message as HTML; None when it's only text (mail-parser would turn
/// that into HTML too).
pub fn html(m: &Message) -> Option<String> {
    if !m.html_body.iter().any(|&i| m.part(i).is_some_and(|p| p.is_text_html())) {
        return None;
    }
    let pieces: Vec<_> = (0..m.html_body.len()).filter_map(|i| m.body_html(i)).collect();
    Some(match pieces.as_slice() {
        [one] => one.to_string(),
        all => all.iter().map(|p| format!("<div>{p}</div>")).collect(),
    })
}

/// The Content-IDs an HTML body shows (`cid:…`), in lower case.
pub fn cids(html: &str) -> HashSet<String> {
    let low = html.to_ascii_lowercase();
    low.match_indices("cid:")
        .map(|(i, _)| {
            let id = low[i + 4..].split(['"', '\'', ')', '>', '<', ' ', '\r', '\n', '\t']).next().unwrap_or("");
            percent_encoding::percent_decode_str(id).decode_utf8_lossy().into_owned()
        })
        .filter(|id| !id.is_empty())
        .collect()
}

/// The Content-ID of an image, in lower case without its brackets.
pub fn image_id(p: &MessagePart) -> Option<String> {
    let image = p.content_type().is_some_and(|c| c.ctype().eq_ignore_ascii_case("image"));
    image.then(|| p.content_id())?.map(|c| c.trim_matches(['<', '>']).to_ascii_lowercase())
}

/// The bytes of an attached file, as they were sent. mail-parser reads a
/// text file as text: one that isn't in UTF-8 (a spreadsheet's CSV) would
/// lose its accents.
pub fn bytes(m: &Message, p: &MessagePart) -> Vec<u8> {
    let sent = || {
        if !matches!(p.body, PartType::Text(_) | PartType::Html(_)) {
            return None;
        }
        let raw = m.raw_message.get(p.offset_body as usize..p.offset_end as usize)?;
        match p.encoding {
            Encoding::None => Some(raw.to_vec()),
            Encoding::Base64 => mail_parser::decoders::base64::base64_decode(raw),
            Encoding::QuotedPrintable => mail_parser::decoders::quoted_printable::quoted_printable_decode(raw),
        }
    };
    sent().unwrap_or_else(|| p.contents().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(raw: &[u8]) -> Message<'_> {
        mail_parser::MessageParser::default().parse(raw).unwrap()
    }

    #[test]
    fn every_piece_is_read() {
        let apple = b"Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nbefore\r\n--b\r\nContent-Type: image/jpeg; name=a.jpg\r\nContent-Disposition: inline; filename=a.jpg\r\nContent-Transfer-Encoding: base64\r\n\r\n/9j/\r\n--b\r\nContent-Type: text/plain\r\n\r\nafter the photo\r\n--b--\r\n";
        let m = parse(apple);
        assert_eq!(text(&m), "before\nafter the photo");
        assert_eq!(html(&m), None);
        assert_eq!(m.attachments().count(), 1);

        let list = b"Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: multipart/alternative; boundary=c\r\n\r\n--c\r\nContent-Type: text/plain\r\n\r\nhi\r\n--c\r\nContent-Type: text/html\r\n\r\n<p>hi</p>\r\n--c--\r\n--b\r\nContent-Type: text/plain\r\n\r\nthe list's lines\r\n--b--\r\n";
        let m = parse(list);
        assert_eq!(text(&m), "hi\nthe list's lines");
        let h = html(&m).unwrap();
        assert!(h.contains("<p>hi</p>") && h.contains("the list"), "{h}");

        assert_eq!(text(&parse(b"Subject: x\r\n\r\none\r\n")), "one\r\n");
    }

    #[test]
    fn images_shown_by_their_id() {
        assert_eq!(cids(r#"<img src="cid:A%40x"> <p style='background:url(CID:b)'> cid:"#), HashSet::from(["a@x".to_string(), "b".to_string()]));
    }

    #[test]
    fn files_keep_their_bytes() {
        for (encoding, body) in [("8bit", b"caf\xe9;1\r\nth\xe9;2".to_vec()), ("base64", b"Y2Fm6TsxDQp0aOk7Mg==".to_vec()), ("quoted-printable", b"caf=E9;1\r\nth=E9;2".to_vec())] {
            let mut raw = format!("Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nhi\r\n--b\r\nContent-Type: text/csv; name=a.csv\r\nContent-Disposition: attachment; filename=a.csv\r\nContent-Transfer-Encoding: {encoding}\r\n\r\n").into_bytes();
            raw.extend(body);
            raw.extend(b"\r\n--b--\r\n");
            let m = parse(&raw);
            assert_eq!(bytes(&m, m.attachments().next().unwrap()), b"caf\xe9;1\r\nth\xe9;2", "{encoding}");
        }
    }
}
