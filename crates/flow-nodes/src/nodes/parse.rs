//! `data.parse`: turns documents into text or a table. CSV becomes rows;
//! PDF, DOCX and HTML become plain text. It reads its input (text, or
//! `{ "base64": … }` for binary files) or a file or folder under the
//! node's `FsPolicy`.

use std::io::Read;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{input, out, scope_with_input};
use crate::{FsPolicy, NodeContext, NodeError, NodeExecutor, Ports, template};

pub struct Parse(pub FsPolicy);

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ParseConfig {
    /// `auto`, `text`, `csv`, `pdf`, `docx` or `html`. `auto` goes by the
    /// file extension, or sniffs the input.
    pub format: String,
    /// A template. Empty parses the input; a folder parses every supported
    /// file in it.
    pub path: String,
    /// CSV: the first row names the columns, so rows become objects.
    pub header: bool,
    /// CSV: one character.
    pub delimiter: String,
}

impl Default for ParseConfig {
    fn default() -> Self {
        Self {
            format: "auto".into(),
            path: String::new(),
            header: true,
            delimiter: ",".into(),
        }
    }
}

/// Files bigger than this aren't parsed.
const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
/// A folder yields at most this many documents...
const MAX_FOLDER_FILES: usize = 500;
/// ...totalling at most this many bytes.
const MAX_FOLDER_BYTES: u64 = 50 * 1024 * 1024;
const MAX_FOLDER_DEPTH: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Text,
    Csv,
    Pdf,
    Docx,
    Html,
}

impl Format {
    fn named(name: &str) -> Result<Option<Self>, NodeError> {
        Ok(Some(match name {
            "auto" => return Ok(None),
            "text" => Self::Text,
            "csv" => Self::Csv,
            "pdf" => Self::Pdf,
            "docx" => Self::Docx,
            "html" => Self::Html,
            other => return Err(NodeError(format!("unknown format `{other}`"))),
        }))
    }

    /// The format a file's extension implies; `None` for files a folder
    /// scan skips.
    fn of_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "txt" | "md" | "markdown" | "text" | "rst" | "org" => Self::Text,
            "csv" | "tsv" => Self::Csv,
            "pdf" => Self::Pdf,
            "docx" => Self::Docx,
            "html" | "htm" | "xhtml" => Self::Html,
            _ => return None,
        })
    }

    /// Guesses from the content: PDF and ZIP (DOCX) by magic bytes, HTML
    /// by a leading tag; anything else is text.
    fn sniff(bytes: &[u8]) -> Self {
        if bytes.starts_with(b"%PDF-") {
            return Self::Pdf;
        }
        if bytes.starts_with(b"PK\x03\x04") {
            return Self::Docx;
        }
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_lowercase();
        let head = head.trim_start();
        if head.starts_with("<!doctype html")
            || head.starts_with("<html")
            || head.starts_with("<body")
        {
            Self::Html
        } else {
            Self::Text
        }
    }
}

struct Csv {
    header: bool,
    delimiter: u8,
}

/// Parses one document. CSV gives a table; everything else gives text.
fn parse_bytes(bytes: &[u8], format: Format, csv: &Csv) -> Result<Value, String> {
    match format {
        Format::Csv => parse_csv(bytes, csv),
        other => to_text(bytes, other).map(Value::String),
    }
}

/// A document as text; CSV stays as its source text.
fn to_text(bytes: &[u8], format: Format) -> Result<String, String> {
    match format {
        Format::Text | Format::Csv => {
            String::from_utf8(bytes.to_vec()).map_err(|_| "it isn't UTF-8 text".to_string())
        }
        Format::Pdf => pdf_extract::extract_text_from_mem(bytes)
            .map(|t| tidy(&t))
            .map_err(|e| format!("couldn't read the PDF: {e}")),
        Format::Docx => docx_text(bytes),
        Format::Html => html_text(bytes),
    }
}

/// Trims each line and collapses runs of blank lines to one.
fn tidy(text: &str) -> String {
    let mut out = String::new();
    let mut blank = 0;
    for line in text.lines().map(str::trim_end) {
        if line.trim().is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        blank = 0;
        out.push_str(line);
    }
    out
}

fn parse_csv(bytes: &[u8], opts: &Csv) -> Result<Value, String> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(opts.header)
        .delimiter(opts.delimiter)
        .flexible(true)
        .from_reader(bytes);
    let bad = |e: csv::Error| format!("couldn't read the CSV: {e}");
    let headers: Vec<String> = if opts.header {
        reader
            .headers()
            .map_err(bad)?
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let h = h.trim();
                if h.is_empty() {
                    format!("column{}", i + 1)
                } else {
                    h.to_string()
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record.map_err(bad)?;
        if opts.header {
            let mut row = Map::new();
            for (i, cell) in record.iter().enumerate() {
                let key = headers
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| format!("column{}", i + 1));
                row.insert(key, cell_value(cell));
            }
            // Short rows still have every column.
            for key in headers.iter().skip(record.len()) {
                row.insert(key.clone(), Value::String(String::new()));
            }
            rows.push(Value::Object(row));
        } else {
            rows.push(Value::Array(record.iter().map(cell_value).collect()));
        }
    }
    Ok(Value::Array(rows))
}

/// A cell as a number when it reads as one and wouldn't lose anything
/// (so `02134` and `+1` stay text), else as text.
fn cell_value(cell: &str) -> Value {
    let t = cell.trim();
    let digits = t.strip_prefix('-').unwrap_or(t);
    let leading_zero = digits.len() > 1 && digits.starts_with('0') && !digits.starts_with("0.");
    if !t.is_empty() && !leading_zero && !t.starts_with('+') {
        if let Ok(n) = t.parse::<i64>() {
            return json!(n);
        }
        if let Ok(f) = t.parse::<f64>()
            && f.is_finite()
            && t.contains('.')
            && !t.ends_with('.')
        {
            return json!(f);
        }
    }
    Value::String(cell.to_string())
}

/// The text of a DOCX's main document: one line per paragraph, tabs and
/// breaks kept, table cells separated by tabs.
fn docx_text(bytes: &[u8]) -> Result<String, String> {
    use quick_xml::events::Event;

    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|e| format!("it isn't a DOCX file: {e}"))?;
    let mut xml = String::new();
    archive
        .by_name("word/document.xml")
        .map_err(|_| "it isn't a DOCX file: no word/document.xml".to_string())?
        .take(MAX_FILE_BYTES * 4)
        .read_to_string(&mut xml)
        .map_err(|e| format!("couldn't read the DOCX: {e}"))?;

    let mut reader = quick_xml::Reader::from_str(&xml);
    let mut text = String::new();
    let mut in_text = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => in_text = e.name().as_ref() == "w:t",
            Ok(Event::Empty(e)) => match e.name().as_ref() {
                "w:tab" => text.push('\t'),
                "w:br" | "w:cr" => text.push('\n'),
                _ => {}
            },
            Ok(Event::Text(t)) if in_text => {
                text.push_str(&t.into_inner());
            }
            Ok(Event::GeneralRef(r)) if in_text => {
                if let Ok(Some(c)) = r.resolve_char_ref() {
                    text.push(c);
                } else {
                    text.push_str(match r.into_inner().as_ref() {
                        "amp" => "&",
                        "lt" => "<",
                        "gt" => ">",
                        "quot" => "\"",
                        "apos" => "'",
                        _ => "",
                    });
                }
            }
            Ok(Event::End(e)) => match e.name().as_ref() {
                "w:t" => in_text = false,
                "w:p" => text.push('\n'),
                "w:tc" => {
                    if text.ends_with('\n') {
                        text.pop();
                    }
                    text.push('\t');
                }
                "w:tr" => {
                    if text.ends_with('\t') {
                        text.pop();
                    }
                    text.push('\n');
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("couldn't read the DOCX: {e}")),
            _ => {}
        }
    }
    Ok(tidy(&text))
}

/// The readable text of an HTML page, without scripts, styles or markup.
pub(super) fn html_text(bytes: &[u8]) -> Result<String, String> {
    html2text::config::plain()
        .string_from_read(bytes, 10_000)
        .map(|t| tidy(&t))
        .map_err(|e| format!("couldn't read the HTML: {e}"))
}

/// Decodes standard base64, ignoring whitespace.
fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut buf = 0u32;
    let mut bits = 0;
    for c in text.bytes().filter(|c| !c.is_ascii_whitespace()) {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => return Err("`base64` isn't valid base64".into()),
        };
        buf = (buf << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Ok(out)
}

/// The bytes to parse from the node's input.
fn input_bytes(value: &Value) -> Result<Vec<u8>, NodeError> {
    match value {
        Value::String(s) => Ok(s.clone().into_bytes()),
        Value::Object(o) if o.get("base64").is_some_and(Value::is_string) => {
            base64_decode(o["base64"].as_str().unwrap_or_default()).map_err(NodeError)
        }
        Value::Object(o) if o.get("text").is_some_and(Value::is_string) => {
            Ok(o["text"].as_str().unwrap_or_default().as_bytes().to_vec())
        }
        Value::Null => Err(NodeError::new(
            "nothing to parse: wire text into the node, or set Path",
        )),
        _ => Err(NodeError::new(
            "the input should be text or { \"base64\": … }; to parse a file, set Path",
        )),
    }
}

/// Every file under `dir` a folder scan reads, sorted, skipping hidden
/// entries.
fn folder_files(dir: &Path, wanted: Option<Format>) -> Result<Vec<PathBuf>, String> {
    fn walk(
        dir: &Path,
        depth: usize,
        wanted: Option<Format>,
        found: &mut Vec<PathBuf>,
    ) -> Result<(), String> {
        let entries =
            std::fs::read_dir(dir).map_err(|e| format!("can't list {}: {e}", dir.display()))?;
        let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if depth < MAX_FOLDER_DEPTH {
                    walk(&path, depth + 1, wanted, found)?;
                }
            } else if let Some(format) = Format::of_path(&path)
                && wanted.is_none_or(|w| w == format)
            {
                if found.len() == MAX_FOLDER_FILES {
                    return Err(format!(
                        "{} has more than {MAX_FOLDER_FILES} documents; parse a smaller folder",
                        dir.display()
                    ));
                }
                found.push(path);
            }
        }
        Ok(())
    }
    let mut found = Vec::new();
    walk(dir, 0, wanted, &mut found)?;
    Ok(found)
}

/// Parses every supported file in `dir` into `{ source, text }`.
fn parse_folder(fs: &FsPolicy, dir: &Path, wanted: Option<Format>) -> Result<Value, NodeError> {
    let mut docs = Vec::new();
    let mut total = 0u64;
    for path in folder_files(dir, wanted).map_err(NodeError)? {
        // Each file is checked on its own, so a symlink can't lead out.
        let raw = path.to_string_lossy();
        let path = fs.readable(&raw)?;
        let bytes = read_file(&path)?;
        total += bytes.len() as u64;
        if total > MAX_FOLDER_BYTES {
            return Err(NodeError(format!(
                "{} holds over {} MB of documents; parse a smaller folder",
                dir.display(),
                MAX_FOLDER_BYTES / (1024 * 1024)
            )));
        }
        let format = Format::of_path(&path).unwrap_or(Format::Text);
        let text =
            to_text(&bytes, format).map_err(|e| NodeError(format!("{}: {e}", path.display())))?;
        docs.push(json!({ "source": path.display().to_string(), "text": text }));
    }
    Ok(Value::Array(docs))
}

fn read_file(path: &Path) -> Result<Vec<u8>, NodeError> {
    let shown = path.display();
    let meta =
        std::fs::metadata(path).map_err(|e| NodeError(format!("can't read {shown}: {e}")))?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(NodeError(format!(
            "{shown} is {} MB; files over 10 MB aren't parsed",
            meta.len() / (1024 * 1024)
        )));
    }
    std::fs::read(path).map_err(|e| NodeError(format!("can't read {shown}: {e}")))
}

#[async_trait]
impl NodeExecutor for Parse {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let ParseConfig {
            format,
            path,
            header,
            delimiter,
        } = crate::config::parse(config)?;
        let format = Format::named(&format)?;
        let delimiter = match delimiter.as_bytes() {
            [d] => *d,
            _ if delimiter == "\\t" || delimiter == "tab" => b'\t',
            _ => return Err(NodeError::new("the delimiter should be one character")),
        };
        let csv = Csv { header, delimiter };
        let scope = scope_with_input(&ctx.scope, &inputs);
        let raw = template::render(&path, &scope)?;
        let raw = raw.trim().to_string();
        let value = input(&inputs);
        let fs = self.0.clone();
        // Parsing is CPU work and file reads block: keep both off the
        // async workers.
        let parsed = tokio::task::spawn_blocking(move || -> Result<Value, NodeError> {
            if raw.is_empty() {
                let bytes = input_bytes(&value)?;
                let format = format.unwrap_or_else(|| Format::sniff(&bytes));
                return parse_bytes(&bytes, format, &csv).map_err(NodeError);
            }
            let path = fs.readable(&raw)?;
            if path.is_dir() {
                return parse_folder(&fs, &path, format);
            }
            let bytes = read_file(&path)?;
            let format = format
                .or_else(|| Format::of_path(&path))
                .unwrap_or_else(|| Format::sniff(&bytes));
            parse_bytes(&bytes, format, &csv)
                .map_err(|e| NodeError(format!("{}: {e}", path.display())))
        })
        .await
        .map_err(|e| NodeError(format!("the parser stopped: {e}")))??;
        Ok(out("out", parsed))
    }
}

/// This module's node types, in palette order.
pub(super) fn builtins() -> Vec<crate::Builtin> {
    use std::sync::Arc;

    use crate::Builtin;
    use crate::schema::*;
    use flow_core::NodeCategory::*;
    use flow_core::PortType::*;
    vec![Builtin::runs(
        cfg(
            io(
                def(
                    "data.parse",
                    "Parse document",
                    Data,
                    "Read CSV, PDF, DOCX or HTML as text or a table",
                    "file-text",
                ),
                vec![port("in", "Input", Any)],
                vec![port("out", "Parsed", Any)],
            ),
            vec![
                (
                    "format",
                    about(
                        choice(
                            "Format",
                            &["auto", "text", "csv", "pdf", "docx", "html"],
                            "auto",
                        ),
                        "CSV gives a table (a list of rows); the rest give text. “auto” goes by the file extension, or looks at the input.",
                    ),
                ),
                (
                    "path",
                    about(
                        placeholder(
                            text("Path", "", Some("template")),
                            "notes/ or {{ input.path }}",
                        ),
                        "Empty parses the input: text, or { \"base64\": … } for PDF and DOCX. A file is read from the allowed folders; a folder gives a list of { source, text }, one per document in it.",
                    ),
                ),
                (
                    "header",
                    about(
                        boolean("First row is headers", true),
                        "CSV: rows become objects keyed by the first row.",
                    ),
                ),
                ("delimiter", text("Delimiter", ",", None)),
            ],
        ),
        |deps| Arc::new(Parse(deps.fs.clone())),
    )]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn csv(header: bool) -> Csv {
        Csv {
            header,
            delimiter: b',',
        }
    }

    async fn run(config: Value, input: Value, fs: FsPolicy) -> Result<Value, NodeError> {
        let ctx = NodeContext::detached(json!({}));
        let got = Parse(fs).execute(out("in", input), &config, &ctx).await?;
        Ok(got["out"].clone())
    }

    #[test]
    fn csv_rows_become_objects_with_typed_cells() {
        let table = parse_csv(
            b"name,zip,score,note\nAda,02134,9.5,\"hi, there\"\nBob,90210,7\n",
            &csv(true),
        )
        .unwrap();
        assert_eq!(
            table,
            json!([
                { "name": "Ada", "zip": "02134", "score": 9.5, "note": "hi, there" },
                { "name": "Bob", "zip": 90210, "score": 7, "note": "" },
            ])
        );
        let rows = parse_csv(
            b"a;1\nb;2\n",
            &Csv {
                header: false,
                delimiter: b';',
            },
        )
        .unwrap();
        assert_eq!(rows, json!([["a", 1], ["b", 2]]));
    }

    #[test]
    fn html_loses_its_markup_and_scripts() {
        let text = html_text(
            b"<html><head><style>p{}</style><script>alert(1)</script></head>\
              <body><h1>Title</h1><p>One &amp; two.</p><p>Three</p></body></html>",
        )
        .unwrap();
        assert!(text.contains("Title"), "{text}");
        assert!(text.contains("One & two."), "{text}");
        assert!(text.contains("Three"), "{text}");
        assert!(!text.contains("alert"), "{text}");
        assert!(!text.contains('<'), "{text}");
    }

    /// A minimal DOCX: just the main document part.
    pub(crate) fn docx(body: &str) -> Vec<u8> {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file(
            "word/document.xml",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        write!(
            zip,
            r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>"#
        )
        .unwrap();
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn docx_paragraphs_become_lines() {
        let bytes = docx(
            r#"<w:p><w:r><w:t>Hello</w:t></w:r><w:r><w:t xml:space="preserve"> world &amp; more</w:t></w:r></w:p>
               <w:p><w:r><w:t>Second</w:t><w:tab/><w:t>col</w:t></w:r></w:p>"#,
        );
        assert_eq!(Format::sniff(&bytes), Format::Docx);
        assert_eq!(
            docx_text(&bytes).unwrap(),
            "Hello world & more\nSecond\tcol"
        );
        assert!(docx_text(b"PK\x03\x04nope").is_err());
    }

    /// A one-page PDF showing `text` in Helvetica.
    pub(crate) fn pdf(text: &str) -> Vec<u8> {
        let stream = format!("BT /F1 12 Tf 72 720 Td ({text}) Tj ET");
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
            format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_string(),
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend(format!("{} 0 obj\n{body}\nendobj\n", i + 1).bytes());
        }
        let xref = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for o in offsets {
            pdf.extend(format!("{o:010} 00000 n \n").bytes());
        }
        pdf.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .bytes(),
        );
        pdf
    }

    #[test]
    fn pdf_text_is_extracted() {
        let bytes = pdf("Quarterly revenue grew");
        assert_eq!(Format::sniff(&bytes), Format::Pdf);
        let text = to_text(&bytes, Format::Pdf).unwrap();
        assert!(text.contains("Quarterly revenue grew"), "{text:?}");
        assert!(to_text(b"%PDF-1.4 broken", Format::Pdf).is_err());
    }

    #[test]
    fn base64_round_trips() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("aGVs\nbG8").unwrap(), b"hello");
        assert!(base64_decode("a*b").is_err());
    }

    #[tokio::test]
    async fn parses_input_files_and_folders() {
        use crate::fs::tests::TempDir;
        let tmp = TempDir::new("parse");
        let root = tmp.0.join("root");
        std::fs::create_dir_all(root.join("notes/sub")).unwrap();
        std::fs::create_dir_all(root.join("notes/.hidden")).unwrap();
        std::fs::write(root.join("notes/a.md"), "# A\nalpha").unwrap();
        std::fs::write(
            root.join("notes/sub/b.docx"),
            docx("<w:p><w:r><w:t>beta</w:t></w:r></w:p>"),
        )
        .unwrap();
        std::fs::write(root.join("notes/c.png"), [0u8, 1, 2]).unwrap();
        std::fs::write(root.join("notes/.hidden/d.md"), "secret").unwrap();
        std::fs::write(root.join("people.csv"), "name,age\nAda,36\n").unwrap();
        let fs = FsPolicy::sandbox(&root);

        // Input text, sniffed or named.
        let got = run(
            json!({}),
            json!("<html><body><p>hi</p></body></html>"),
            fs.clone(),
        )
        .await;
        assert_eq!(got.unwrap(), json!("hi"));
        let got = run(json!({ "format": "csv" }), json!("x\n1\n"), fs.clone()).await;
        assert_eq!(got.unwrap(), json!([{ "x": 1 }]));
        let got = run(json!({}), json!({ "base64": "aGVsbG8=" }), fs.clone()).await;
        assert_eq!(got.unwrap(), json!("hello"));
        let err = run(json!({}), Value::Null, fs.clone()).await.unwrap_err();
        assert!(err.0.contains("nothing to parse"), "{err}");

        // A file, by extension.
        let got = run(json!({ "path": "people.csv" }), Value::Null, fs.clone()).await;
        assert_eq!(got.unwrap(), json!([{ "name": "Ada", "age": 36 }]));

        // A folder: supported, visible files, sorted, recursively.
        let got = run(json!({ "path": "notes" }), Value::Null, fs.clone())
            .await
            .unwrap();
        let sources: Vec<_> = got
            .as_array()
            .unwrap()
            .iter()
            .map(|d| {
                d["source"]
                    .as_str()
                    .unwrap()
                    .rsplit('/')
                    .next()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(sources, ["a.md", "b.docx"]);
        assert_eq!(got[1]["text"], json!("beta"));
        let got = run(
            json!({ "path": "notes", "format": "docx" }),
            Value::Null,
            fs.clone(),
        )
        .await
        .unwrap();
        assert_eq!(got.as_array().unwrap().len(), 1);

        // Outside the sandbox.
        let err = run(json!({ "path": "../x" }), Value::Null, fs)
            .await
            .unwrap_err();
        assert!(err.0.contains(".."), "{err}");
    }
}
