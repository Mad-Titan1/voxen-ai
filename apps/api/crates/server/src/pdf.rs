//! A tiny PDF writer: A4 pages, Helvetica text and straight lines. Enough for
//! picking slips and tax invoices without a heavy dependency.

use std::fmt::Write as _;

pub const PAGE_W: f32 = 595.0;
pub const PAGE_H: f32 = 842.0;

#[derive(Default)]
pub struct Pdf {
    pages: Vec<String>,
    current: String,
}

/// Escapes text for a PDF string. Characters outside Latin-1 become '?'.
fn escape(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '(' | ')' | '\\' => {
                out.push(b'\\');
                out.push(ch as u8);
            }
            '\n' | '\r' | '\t' => out.push(b' '),
            c if (c as u32) < 256 => out.push(u8::try_from(c as u32).unwrap_or(b'?')),
            '\u{2013}' | '\u{2014}' => out.push(b'-'),
            '\u{2018}' | '\u{2019}' => out.push(b'\''),
            '\u{201C}' | '\u{201D}' => out.push(b'"'),
            _ => out.push(b'?'),
        }
    }
    out
}

/// Rough Helvetica width, for right-aligning numbers.
#[must_use]
pub fn text_width(s: &str, size: f32) -> f32 {
    let units: f32 = s
        .chars()
        .map(|c| match c {
            '0'..='9' | ' ' => 556.0,
            ',' | '.' => 278.0,
            'R' => 722.0,
            'i' | 'l' | 'j' | '\'' => 222.0,
            'm' | 'w' | 'M' | 'W' => 833.0,
            c if c.is_uppercase() => 667.0,
            _ => 500.0,
        })
        .sum();
    units * size / 1000.0
}

impl Pdf {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Text with its baseline at (x, y) from the bottom-left corner.
    pub fn text(&mut self, x: f32, y: f32, size: f32, bold: bool, s: &str) {
        let font = if bold { "F2" } else { "F1" };
        let _ = write!(self.current, "BT /{font} {size} Tf {x:.1} {y:.1} Td (");
        // Content is Latin-1 bytes; String holds them via char mapping.
        for b in escape(s) {
            self.current.push(char::from(b));
        }
        self.current.push_str(") Tj ET\n");
    }

    /// Right-aligned text ending at `right`.
    pub fn text_right(&mut self, right: f32, y: f32, size: f32, bold: bool, s: &str) {
        self.text(right - text_width(s, size), y, size, bold, s);
    }

    pub fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32) {
        let _ = writeln!(
            self.current,
            "{width:.2} w {x1:.1} {y1:.1} m {x2:.1} {y2:.1} l S"
        );
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        let _ = writeln!(self.current, "0.8 w {x:.1} {y:.1} {w:.1} {h:.1} re S");
    }

    pub fn new_page(&mut self) {
        let page = std::mem::take(&mut self.current);
        self.pages.push(page);
    }

    /// The finished file.
    #[must_use]
    pub fn finish(mut self) -> Vec<u8> {
        if !self.current.is_empty() || self.pages.is_empty() {
            self.new_page();
        }
        let n = self.pages.len();
        // Objects: 1 catalog, 2 pages, 3 F1, 4 F2, then (page, content) pairs.
        let mut objects: Vec<Vec<u8>> = Vec::new();
        objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
        let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 5 + i * 2)).collect();
        objects
            .push(format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")).into_bytes());
        objects.push(
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
                .to_vec(),
        );
        objects.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>".to_vec());
        for (i, content) in self.pages.iter().enumerate() {
            let content_bytes: Vec<u8> = content
                .chars()
                .map(|c| u8::try_from(c as u32).unwrap_or(b'?'))
                .collect();
            objects.push(
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {PAGE_W} {PAGE_H}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {} 0 R >>",
                    6 + i * 2
                )
                .into_bytes(),
            );
            let mut stream =
                format!("<< /Length {} >>\nstream\n", content_bytes.len()).into_bytes();
            stream.extend_from_slice(&content_bytes);
            stream.extend_from_slice(b"\nendstream");
            objects.push(stream);
        }
        let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut offsets = Vec::with_capacity(objects.len());
        for (i, obj) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(obj);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        let mut tail = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for o in offsets {
            let _ = writeln!(tail, "{o:010} 00000 n ");
        }
        let _ = write!(
            tail,
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        );
        out.extend_from_slice(tail.as_bytes());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_valid_looking_pdf() {
        let mut p = Pdf::new();
        p.text(50.0, 800.0, 14.0, true, "Picking slip (VX-00001) – café");
        p.line(50.0, 790.0, 545.0, 790.0, 1.0);
        p.new_page();
        p.text(50.0, 800.0, 10.0, false, "Page 2");
        let bytes = p.finish();
        let s = String::from_utf8_lossy(&bytes);
        assert!(s.starts_with("%PDF-1.4"));
        assert!(s.contains("/Count 2"));
        assert!(s.contains("Picking slip \\(VX-00001\\) - caf"));
        assert!(s.trim_end().ends_with("%%EOF"));
        // xref offsets point at the objects.
        let xref_at: usize = s
            .rsplit("startxref\n")
            .next()
            .unwrap_or("")
            .lines()
            .next()
            .unwrap_or("0")
            .parse()
            .unwrap_or(0);
        assert!(bytes[xref_at..].starts_with(b"xref"));
    }
}
