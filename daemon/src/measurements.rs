use std::sync::Arc;

use anyhow::Error;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use log::{debug, error};
use rayhunter::measurements::{Measurement, Thinner, extract};
use rayhunter::qmdl::QmdlMessageReader;
use tokio::io::{AsyncRead, AsyncSeek, AsyncWrite, AsyncWriteExt, BufWriter, duplex};
use tokio_util::io::ReaderStream;

use crate::pcap::open_recording;
use crate::server::ServerState;

/// One reading per cell is kept for each interval of this length
const INTERVAL_MS: i64 = 10_000;

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/measurements/{name}",
    tag = "Recordings",
    responses(
        (status = StatusCode::OK, description = "Measurements, one JSON object per line", content_type = "application/x-ndjson"),
        (status = StatusCode::NOT_FOUND, description = "Could not find file {name}"),
        (status = StatusCode::SERVICE_UNAVAILABLE, description = "QMDL file is empty")
    ),
    params(
        ("name" = String, Path, description = "QMDL filename to read measurements from")
    ),
    summary = "Download radio measurements",
    description = "Stream the signal strengths, physical cell IDs and full channel numbers in recording {name} as newline-delimited JSON. These aren't part of the PCAP file. Each line has a `type` of `cell` (a tower's identity), `serving` or `neighbor` (signal strength), and for each cell the strongest reading per 10 seconds is kept."
))]
pub async fn get_measurements(
    State(state): State<Arc<ServerState>>,
    Path(name): Path<String>,
) -> Result<Response, (StatusCode, String)> {
    let qmdl_store = state.qmdl_store_lock.read().await;
    let (_, qmdl_reader) = open_recording(&qmdl_store, &name).await?;
    drop(qmdl_store);

    let (reader, writer) = duplex(8 * 1024);
    tokio::spawn(async move {
        if let Err(e) = write_measurements(writer, qmdl_reader).await {
            error!("failed to write measurements: {e:?}");
        }
    });

    let headers = [(CONTENT_TYPE, "application/x-ndjson")];
    let body = Body::from_stream(ReaderStream::new(reader));
    Ok((headers, body).into_response())
}

async fn write_measurements<R, W>(writer: W, mut reader: QmdlMessageReader<R>) -> Result<(), Error>
where
    W: AsyncWrite + Unpin,
    R: AsyncRead + AsyncSeek + Unpin,
{
    let mut writer = BufWriter::new(writer);
    let mut thinner = Thinner::new(INTERVAL_MS);
    while let Some(maybe_msg) = reader.get_next_message().await? {
        match maybe_msg {
            Ok(msg) => {
                for measurement in extract(msg) {
                    write_lines(&mut writer, thinner.push(measurement)).await?;
                }
            }
            // the pcap export already reports these as errors
            Err(e) => debug!("error parsing message: {e:?}"),
        }
    }
    write_lines(&mut writer, thinner.finish()).await?;
    writer.shutdown().await?;
    Ok(())
}

async fn write_lines<W>(writer: &mut W, measurements: Vec<Measurement>) -> Result<(), Error>
where
    W: AsyncWrite + Unpin,
{
    for measurement in measurements {
        let mut line = serde_json::to_vec(&measurement)?;
        line.push(b'\n');
        writer.write_all(&line).await?;
    }
    Ok(())
}
