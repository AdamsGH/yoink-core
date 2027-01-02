use super::*;
use std::collections::HashMap;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};
use yoink_worker_protocol::{ClipRange, DownloadOptions, MediaMode, TaskKind, WorkerRequest};

const JPEG: &[u8] = include_bytes!("../../yoink-executor/tests/clip-preview.jpg");

#[test]
fn cached_clip_cover_is_only_a_file_id_and_respects_spoilers() {
    let cached = yoink_domain::CachedMedia::new(CachedMediaKind::Video, "video-id".into(), 1024)
        .unwrap()
        .with_cover_file_id(Some("cover-id".into()))
        .unwrap();
    let artifact = DeliveryArtifact::Cached(cached);
    let images = clip_images(&artifact, false, &mut Attachments::default()).unwrap();
    assert!(images.thumbnail.is_none());
    assert_eq!(serde_json::to_value(images.cover).unwrap(), "cover-id");
    assert!(clip_images(&artifact, true, &mut Attachments::default()).is_none());
}

async fn artifacts(count: usize) -> Vec<DeliveryArtifact> {
    let temp = tempfile::tempdir().unwrap();
    let executor = yoink_executor::Executor::new(yoink_executor::ExecutorConfig {
        program: "/usr/bin/env".into(),
        args: vec![
            "node".into(),
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../yoink-executor/tests/fixture.mjs"
            )
            .into(),
            "clip-preview".into(),
            count.to_string(),
        ],
        workspace_root: temp.path().into(),
        timeout: Duration::from_secs(10),
        processing_timeout: Duration::from_secs(5),
        socket_timeout: Duration::from_secs(2),
        max_artifact_bytes: 4096,
        max_workspace_bytes: 8192,
        max_output_bytes: 8192,
        max_artifacts: 2,
        allowed_proxy_origins: vec![],
        allowed_private_origins: vec![],
    })
    .unwrap();
    let request = WorkerRequest {
        version: yoink_worker_protocol::PROTOCOL_VERSION,
        operation_id: uuid::Uuid::new_v4(),
        attempt: 1,
        source_url: HttpSourceUrl::parse("https://youtu.be/abcdefghijk").unwrap(),
        task: TaskKind::Download {
            media_mode: MediaMode::Video,
        },
        options: DownloadOptions {
            clips: vec![
                ClipRange {
                    start_seconds: 1.0,
                    end_seconds: 2.0
                };
                count
            ],
            ..Default::default()
        },
        network: None,
    };
    executor
        .execute(&request, CancellationToken::new())
        .await
        .unwrap()
        .into_iter()
        .map(DeliveryArtifact::Upload)
        .collect()
}

fn split_at_bytes<'a>(all: &'a [u8], separator: &[u8]) -> (&'a [u8], &'a [u8]) {
    let index = all
        .windows(separator.len())
        .position(|w| w == separator)
        .unwrap();
    (&all[..index], &all[index + separator.len()..])
}

async fn multipart(stream: &mut TcpStream, method: &str) -> HashMap<String, Vec<u8>> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    assert!(line.contains(&format!("/{method} ")), "{line}");
    let mut headers = HashMap::new();
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').unwrap();
        headers.insert(key.to_ascii_lowercase(), value.trim().to_owned());
    }

    let mut body = Vec::new();
    if let Some(size) = headers.get("content-length") {
        body.resize(size.parse().unwrap(), 0);
        reader.read_exact(&mut body).await.unwrap();
    } else {
        assert_eq!(headers["transfer-encoding"], "chunked");
        loop {
            line.clear();
            assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
            let size = usize::from_str_radix(line.trim(), 16).unwrap();
            if size == 0 {
                line.clear();
                reader.read_line(&mut line).await.unwrap();
                break;
            }
            let offset = body.len();
            body.resize(offset + size + 2, 0);
            reader.read_exact(&mut body[offset..]).await.unwrap();
            assert_eq!(&body[offset + size..], b"\r\n");
            body.truncate(offset + size);
        }
    }

    let boundary = headers["content-type"]
        .strip_prefix("multipart/form-data; boundary=")
        .unwrap();
    let separator = format!("\r\n--{boundary}");
    let start = format!("--{boundary}");
    let mut body = body.strip_prefix(start.as_bytes()).unwrap();
    let mut parts = HashMap::new();
    while let Some(part) = body.strip_prefix(b"\r\n") {
        let (header, data) = split_at_bytes(part, b"\r\n\r\n");
        let header = std::str::from_utf8(header).unwrap();
        let name = header
            .split(';')
            .map(str::trim)
            .find_map(|value| value.strip_prefix("name=\"")?.split('"').next())
            .unwrap();
        let (bytes, after) = split_at_bytes(data, separator.as_bytes());
        assert!(parts.insert(name.to_owned(), bytes.to_vec()).is_none());
        body = after;
    }
    assert_eq!(body, b"--\r\n");
    parts
}

fn video_receipt(index: usize) -> serde_json::Value {
    serde_json::json!({
        "message_id": 1 + index, "date": 0, "chat": {"id": 43, "type": "private"},
        "video": {
            "file_id": format!("video-{index}"), "file_unique_id": format!("unique-{index}"),
            "width": 32, "height": 24, "duration": 1, "mime_type": "video/mp4",
            "cover": [
                {"file_id": "large-cover", "file_unique_id": "cover-1", "width": 32, "height": 24},
                {"file_id": "small-cover", "file_unique_id": "cover-2", "width": 16, "height": 12}
            ],
            "thumbnail": {
                "file_id": "thumbnail", "file_unique_id": "thumb-id", "width": 32, "height": 24
            }
        }
    })
}

async fn exercise_fresh_clip_upload(count: usize, reject_preview: bool, spoiler: bool) {
    let artifacts = artifacts(count).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        for attempt in 0..=usize::from(reject_preview) {
            let mut socket = listener.accept().await.unwrap().0;
            let method = if count == 1 {
                "SendVideo"
            } else {
                "SendMediaGroup"
            };
            let parts = multipart(&mut socket, method).await;
            let media: Vec<serde_json::Value> = if count == 1 {
                vec![serde_json::Value::Object(
                    parts
                        .iter()
                        .filter(|(key, _)| {
                            [
                                "video",
                                "cover",
                                "thumbnail",
                                "has_spoiler",
                                "supports_streaming",
                            ]
                            .contains(&key.as_str())
                        })
                        .map(|(key, value)| {
                            let value = std::str::from_utf8(value).unwrap();
                            (
                                key.clone(),
                                serde_json::from_str(value).unwrap_or_else(|_| value.into()),
                            )
                        })
                        .collect(),
                )]
            } else {
                serde_json::from_slice(&parts["media"]).unwrap()
            };
            assert_eq!(media.len(), count);
            let mut image_keys = HashSet::new();
            for (index, item) in media.iter().enumerate() {
                let part = |field: &str| {
                    item[field]
                        .as_str()
                        .unwrap()
                        .strip_prefix("attach://")
                        .unwrap()
                };
                let file = &parts[part(if count == 1 { "video" } else { "media" })];
                assert_eq!(&file[4..8], b"ftyp");
                assert!(file.ends_with(format!("clip-{index}").as_bytes()));
                assert_eq!(file.len(), 22);
                assert_eq!(item["supports_streaming"], true);
                assert_eq!(item["has_spoiler"].as_bool().unwrap_or(false), spoiler);
                if attempt == 0 && !spoiler {
                    for field in ["thumbnail", "cover"] {
                        let key = part(field);
                        assert!(image_keys.insert(key));
                        assert_eq!(parts[key], JPEG);
                    }
                } else {
                    assert!(item.get("cover").is_none());
                    assert!(item.get("thumbnail").is_none());
                }
            }
            let (response, status) = if reject_preview && attempt == 0 {
                (r#"{"ok":false,"error_code":400,"description":"Bad Request: IMAGE_PROCESS_FAILED"}"#.to_owned(),
                 "400 Bad Request")
            } else {
                let result = if count == 1 {
                    video_receipt(0)
                } else {
                    serde_json::Value::Array((0..count).map(video_receipt).collect())
                };
                (
                    serde_json::json!({"ok": true, "result": result}).to_string(),
                    "200 OK",
                )
            };
            socket.write_all(format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                response.len()
            ).as_bytes()).await.unwrap();
        }
    });
    let bot = Bot::with_client(
        "123:fixture",
        reqwest::Client::builder().no_proxy().build().unwrap(),
    )
    .set_api_url(format!("http://{address}/").parse().unwrap());
    let bot = media_transport::MediaClient::from(bot);
    let target = DeliveryTarget::new(123, 43, None, None).unwrap();
    let kinds = vec![MediaKind::Video; count];
    let messages = if count == 1 {
        send_single(
            &bot,
            target,
            (MediaKind::Video, artifacts.into_iter().next().unwrap()),
            None,
            None,
            spoiler,
            None,
        )
        .await
        .map(|message| vec![message])
    } else {
        send_group(&bot, target, (&kinds, artifacts), None, spoiler, None, None).await
    }
    .unwrap();
    let receipts = validate_messages(messages, &kinds, 43, None, true).unwrap();
    for (index, receipt) in receipts.into_iter().enumerate() {
        assert_eq!(receipt.file_id, Some(format!("video-{index}")));
        assert_eq!(receipt.cover_file_id.as_deref(), Some("large-cover"));
    }
    server.await.unwrap();
}

#[tokio::test]
async fn single_and_album_clip_thumbnails_and_covers_are_multipart_bytes() {
    for count in [1, 2] {
        for (retry, spoiler) in [(false, false), (true, false), (false, true)] {
            tokio::time::timeout(
                Duration::from_secs(15),
                exercise_fresh_clip_upload(count, retry, spoiler),
            )
            .await
            .unwrap();
        }
    }
}
