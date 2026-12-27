use anyhow::{Result, ensure};
use parquet::file::reader::{FileReader, SerializedFileReader};
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use std::{
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

const LIMIT: usize = 100_000;
#[derive(Default, serde::Deserialize)]
pub struct Table {
    pub header: Vec<String>,
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(default)]
    pub catalog: Vec<[String; 2]>,
    #[serde(default)]
    pub fields: Vec<Vec<String>>,
    pub rows: Vec<Vec<String>>,
    pub note: String,
}

fn display_value(value: serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text,
        other => other.to_string(),
    }
}

impl Table {
    fn prepare(&mut self) {
        if !self.types.is_empty() {
            return;
        }
        self.types = (0..self.header.len())
            .map(|i| {
                let mut kind = "unknown";
                for v in self
                    .rows
                    .iter()
                    .filter_map(|r| r.get(i))
                    .filter(|v| !v.is_empty())
                {
                    let next = if v.parse::<i64>().is_ok() {
                        "integer"
                    } else if v.parse::<f64>().is_ok() {
                        "float"
                    } else if v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("false") {
                        "bool"
                    } else {
                        "text"
                    };
                    kind = match (kind, next) {
                        ("unknown", n) => n,
                        ("integer", "float") | ("float", "integer") => "float",
                        (a, b) if a == b => a,
                        _ => "text",
                    };
                    if kind == "text" {
                        break;
                    }
                }
                format!("~{kind}")
            })
            .collect();
    }

    pub fn schema(&self) -> Self {
        if !self.fields.is_empty() {
            return Self {
                header: vec![
                    "Column".into(),
                    "Type".into(),
                    "Nullable".into(),
                    "Default".into(),
                ],
                rows: self.fields.clone(),
                note: format!("{} · columns", self.note),
                ..Default::default()
            };
        }
        Self {
            header: vec!["Column".into(), "Type".into()],
            rows: self
                .header
                .iter()
                .zip(&self.types)
                .map(|(n, t)| vec![n.clone(), t.clone()])
                .collect(),
            note: format!("{} · columns", self.note),
            ..Default::default()
        }
    }

    fn push_record(&mut self, object: serde_json::Map<String, serde_json::Value>) {
        let mut row = vec![String::new(); self.header.len()];
        for (key, value) in object {
            let text = display_value(value);
            if let Some(index) = self.header.iter().position(|name| name == &key) {
                row[index] = text;
            } else {
                self.header.push(key);
                row.push(text);
            }
        }
        self.rows.push(row);
    }

    pub fn read(path: &Path, table: Option<&str>) -> Result<Self> {
        let mut out = Table::default();
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        match ext.as_str() {
            "sqlite" | "sqlite3" | "db" => {
                let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
                let mut names=db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")?;
                let names = names
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let name = table
                    .filter(|s| !s.is_empty())
                    .or_else(|| names.first().map(String::as_str))
                    .unwrap_or_default();
                ensure!(
                    names.iter().any(|n| n == name),
                    "Choose a table: {}",
                    names.join(", ")
                );
                out.note = name.into();
                out.catalog = names.iter().map(|n| [String::new(), n.clone()]).collect();
                let mut columns =
                    db.prepare("SELECT name, type FROM pragma_table_xinfo(?1) WHERE hidden != 1")?;
                let types = columns
                    .query_map([name], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })?
                    .collect::<rusqlite::Result<std::collections::HashMap<_, _>>>()?;
                let mut stmt = db.prepare(&format!(
                    "SELECT * FROM \"{}\" LIMIT {}",
                    name.replace('"', "\"\""),
                    LIMIT + 1
                ))?;
                out.header = stmt.column_names().into_iter().map(String::from).collect();
                out.types = out
                    .header
                    .iter()
                    .map(|n| {
                        types
                            .get(n)
                            .filter(|s| !s.is_empty())
                            .cloned()
                            .unwrap_or_else(|| "dynamic".into())
                    })
                    .collect();
                let mut rows = stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let mut cells = Vec::new();
                    for i in 0..out.header.len() {
                        cells.push(match row.get_ref(i)? {
                            ValueRef::Null => "NULL".into(),
                            ValueRef::Integer(v) => v.to_string(),
                            ValueRef::Real(v) => v.to_string(),
                            ValueRef::Text(v) => String::from_utf8_lossy(v).into_owned(),
                            ValueRef::Blob(v) => format!("[{} bytes]", v.len()),
                        });
                    }
                    out.rows.push(cells);
                }
            }
            "parquet" | "pq" => {
                let reader = SerializedFileReader::new(File::open(path)?)?;
                for row in reader.get_row_iter(None)?.take(LIMIT + 1) {
                    let row = row?;
                    if out.header.is_empty() {
                        out.header = row.get_column_iter().map(|(n, _)| n.clone()).collect();
                    }
                    out.rows
                        .push(row.get_column_iter().map(|(_, v)| v.to_string()).collect());
                }
            }
            "jsonl" | "ndjson" => {
                for line in BufReader::new(File::open(path)?).lines().take(LIMIT + 1) {
                    let line = line?;
                    if line.trim().is_empty() {
                        continue;
                    }
                    let object: serde_json::Map<String, serde_json::Value> =
                        serde_json::from_str(&line)?;
                    out.push_record(object);
                }
            }
            "csv" | "tsv" => {
                out.note = "~ inferred types".into();
                let mut reader = csv::ReaderBuilder::new()
                    .delimiter(if ext == "tsv" { b'\t' } else { b',' })
                    .flexible(true)
                    .from_path(path)?;
                out.header = reader.headers()?.iter().map(String::from).collect();
                for row in reader.records().take(LIMIT + 1) {
                    out.rows.push(row?.iter().map(String::from).collect());
                }
            }
            _ => anyhow::bail!("Use CSV, TSV, JSON, JSONL, CBOR, SQLite or Parquet"),
        }
        if out.rows.len() > LIMIT {
            out.rows.truncate(LIMIT);
            out.note = format!("First {LIMIT} rows only   {}", out.note);
        }
        out.prepare();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn delimited_and_sparse_records() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for (ext, text) in [
            ("csv", "key,value\nA,\"b,c\"\n"),
            ("tsv", "key\tvalue\nA\tb,c\n"),
        ] {
            let file = dir.path().join(format!("sample.{ext}"));
            fs::write(&file, text)?;
            let table = Table::read(&file, None)?;
            assert_eq!(table.rows[0], ["A", "b,c"]);
            assert_eq!(table.types, ["~text", "~text"]);
        }
        let file = dir.path().join("data.jsonl");
        fs::write(&file, "{\"a\":1}\n{\"b\":true}\n")?;
        let table = Table::read(&file, None)?;
        assert_eq!(table.header, ["a", "b"]);
        assert_eq!(table.rows[1], ["", "true"]);
        Ok(())
    }
    #[test]
    fn sqlite_table_selection() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("test.db");
        Connection::open(&file)?.execute_batch(
            "CREATE TABLE a(n INTEGER); CREATE TABLE b(n TEXT); INSERT INTO b VALUES ('test');",
        )?;
        let first = Table::read(&file, None)?;
        assert_eq!(first.types, ["INTEGER"]);
        assert_eq!(first.catalog.len(), 2);
        let second = Table::read(&file, Some("b"))?;
        assert_eq!(second.rows[0], ["test"]);
        assert_eq!(second.schema().rows[0], ["n", "TEXT"]);
        assert!(Table::read(&file, Some("missing")).is_err());
        Ok(())
    }
    #[test]
    fn parquet_round_trip() -> Result<()> {
        use parquet::{
            data_type::Int32Type, file::writer::SerializedFileWriter,
            schema::parser::parse_message_type,
        };
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("test.parquet");
        let schema = parse_message_type("message test { REQUIRED INT32 id; }")?;
        let mut writer =
            SerializedFileWriter::new(File::create(&file)?, schema.into(), Default::default())?;
        let mut group = writer.next_row_group()?;
        let mut col = group.next_column()?.unwrap();
        col.typed::<Int32Type>().write_batch(&[42], None, None)?;
        col.close()?;
        group.close()?;
        writer.close()?;
        let table = Table::read(&file, None)?;
        assert_eq!(table.header, ["id"]);
        assert_eq!(table.rows[0], ["42"]);
        Ok(())
    }
}
