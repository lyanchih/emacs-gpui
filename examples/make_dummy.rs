//! Generate the same readings in the file formats supported by gpui-data.
use anyhow::Result;
use parquet::{
    data_type::{DoubleType, Int32Type},
    file::writer::SerializedFileWriter,
    schema::parser::parse_message_type,
};
use serde::Serialize;
use serde_json::json;
use std::{
    env,
    fs::{self, File},
    io::{BufWriter, Write},
    path::PathBuf,
};

#[derive(Serialize)]
struct Reading {
    id: i32,
    device_id: i32,
    temperature: f64,
    humidity: i32,
    online: bool,
    recorded_at: String,
}

fn main() -> Result<()> {
    let dir = PathBuf::from(env::args_os().nth(1).expect("output directory"));
    let rows: Vec<_> = (0..1440)
        .map(|i| Reading {
            id: i + 1,
            device_id: i % 3 + 1,
            temperature: 18.0 + f64::from((i * 17) % 155) / 10.0,
            humidity: 40 + (i * 11) % 46,
            online: i % 37 != 0,
            recorded_at: format!("2026-01-01 {:02}:{:02}:00", i / 60, i % 60),
        })
        .collect();
    for (ext, separator) in [("csv", b','), ("tsv", b'\t')] {
        let mut writer = csv::WriterBuilder::new()
            .delimiter(separator)
            .from_path(dir.join(format!("readings.{ext}")))?;
        for row in &rows {
            writer.serialize(row)?;
        }
        writer.flush()?;
    }
    let mut lines = BufWriter::new(File::create(dir.join("readings.jsonl"))?);
    for row in &rows {
        writeln!(lines, "{}", serde_json::to_string(row)?)?;
    }
    lines.flush()?;

    let sites = ["台北實驗室", "Studio, East", "Warehouse"];
    let mut devices = Vec::new();
    let mut sql = String::from(
        "CREATE TABLE devices (id INTEGER PRIMARY KEY, location VARCHAR(64) NOT NULL, firmware VARCHAR(20));\nCREATE TABLE readings (id INTEGER PRIMARY KEY, device_id INTEGER NOT NULL REFERENCES devices(id), temperature DOUBLE PRECISION, humidity INTEGER, online BOOLEAN, recorded_at TIMESTAMP);\nCREATE TABLE alerts (id INTEGER PRIMARY KEY, device_id INTEGER REFERENCES devices(id), severity VARCHAR(16), message VARCHAR(80));\n",
    );
    for (i, site) in sites.iter().enumerate() {
        let id = i as i32 + 1;
        let firmware = (id != 3).then_some("v2.1");
        devices.push(json!({
            "id":id,"location":site,"firmware":firmware,
            "settings":{"enabled":id!=3,"thresholds":{"min":18,"max":30}},
            "history":rows.iter().filter(|r| r.device_id==id).take(4).collect::<Vec<_>>()
        }));
        sql.push_str(&format!(
            "INSERT INTO devices VALUES ({id}, '{site}', {});\n",
            if firmware.is_some() { "'v2.1'" } else { "NULL" }
        ));
    }
    sql.push_str(
        "INSERT INTO alerts VALUES (1,1,'warning','High humidity'),(2,3,'info','Maintenance');\n",
    );
    for chunk in rows.chunks(120) {
        sql.push_str("INSERT INTO readings VALUES\n");
        for (i, r) in chunk.iter().enumerate() {
            if i > 0 {
                sql.push_str(",\n");
            }
            sql.push_str(&format!(
                "({},{},{:.1},{},{},'{}')",
                r.id, r.device_id, r.temperature, r.humidity, r.online, r.recorded_at
            ));
        }
        sql.push_str(";\n");
    }
    fs::write(dir.join("seed.sql"), &sql)?;
    let db = rusqlite::Connection::open(dir.join("sensors.sqlite"))?;
    db.execute_batch(&format!("BEGIN;\n{sql}\nCOMMIT;"))?;
    let document = json!({"network":"demo","devices":devices,"metadata":{"labels":["lab","測試"],"owner":null}});
    serde_json::to_writer_pretty(File::create(dir.join("devices.json"))?, &document)?;
    ciborium::into_writer(&document, File::create(dir.join("devices.cbor"))?)?;
    ciborium::into_writer(
        &ciborium::Value::Map(vec![
            ("sensor".into(), "studio".into()),
            (
                "samples".into(),
                ciborium::Value::Bytes(vec![0, 1, 42, 255]),
            ),
            ("online".into(), true.into()),
        ]),
        File::create(dir.join("packet.cbor"))?,
    )?;

    let schema = parse_message_type(
        "message readings { REQUIRED INT32 id; REQUIRED INT32 device_id; REQUIRED DOUBLE temperature; REQUIRED INT32 humidity; REQUIRED BOOLEAN online; REQUIRED BINARY recorded_at (UTF8); }",
    )?;
    let mut writer = SerializedFileWriter::new(
        File::create(dir.join("readings.parquet"))?,
        schema.into(),
        Default::default(),
    )?;
    let mut group = writer.next_row_group()?;
    macro_rules! column {
        ($ty:ty, $get:expr) => {{
            let mut col = group.next_column()?.unwrap();
            col.typed::<$ty>().write_batch(
                &rows.iter().map($get).collect::<Vec<_>>(),
                None,
                None,
            )?;
            col.close()?;
        }};
    }
    column!(Int32Type, |r| r.id);
    column!(Int32Type, |r| r.device_id);
    column!(DoubleType, |r| r.temperature);
    column!(Int32Type, |r| r.humidity);
    column!(parquet::data_type::BoolType, |r| r.online);
    column!(parquet::data_type::ByteArrayType, |r| r
        .recorded_at
        .as_str()
        .into());
    group.close()?;
    writer.close()?;
    Ok(())
}
