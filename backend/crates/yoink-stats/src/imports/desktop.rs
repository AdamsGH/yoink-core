use crate::{Error, Stats};
use chrono::{DateTime, NaiveDateTime, Utc};
use serde_json::Value;
use turso::transaction::TransactionBehavior;
use yoink_access::Role;
use yoink_db::{Transaction, query};

type Ownership<'a> = (
    &'a tokio_util::task::TaskTracker,
    Option<(std::sync::Arc<super::ImportInput>, u64)>,
);

#[derive(Clone, Copy, Debug, Default)]
pub struct ImportCounts {
    pub inserted: u64,
    pub skipped: u64,
    pub duplicates: u64,
    pub unsupported: u64,
    pub events: u64,
    pub total: u64,
}
fn user(v: &Value) -> Option<i64> {
    v.as_str()
        .and_then(|s| s.strip_prefix("user"))
        .and_then(|s| s.parse().ok())
        .or_else(|| v.as_i64())
        .filter(|id| *id > 0)
}
fn flatten(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.to_owned();
    }
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().or_else(|| v["text"].as_str()))
                .collect()
        })
        .unwrap_or_default()
}
// Desktop rich text nests inline spans and block containers. Only collect
// visible text, never metadata such as file paths, IDs or link targets.
fn rich_text(value: &Value, out: &mut String) {
    match value {
        Value::String(s) => out.push_str(s),
        Value::Array(values) => {
            for v in values {
                rich_text(v, out);
            }
        }
        Value::Object(obj) => {
            for key in [
                "title", "text", "blocks", "items", "rows", "cells", "answers", "caption",
            ] {
                if let Some(child) = obj.get(key) {
                    if let Some(parts) = child.as_array().filter(|_| key != "text") {
                        for part in parts {
                            if !out.is_empty() {
                                out.push('\n');
                            }
                            rich_text(part, out);
                        }
                    } else {
                        rich_text(child, out);
                    }
                }
            }
        }
        _ => {}
    }
}
fn date(v: &Value) -> Result<i64, Error> {
    let s = v["date"].as_str().ok_or(Error::Invalid)?;
    let d = DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").map(|d| d.and_utc()))
        .map_err(|_| Error::Invalid)?;
    if d.timestamp() < 0 {
        return Err(Error::Invalid);
    }
    Ok(d.timestamp_micros())
}
fn bounded(s: Option<&str>, max: usize) -> Result<Option<&str>, Error> {
    if s.is_some_and(|s| s.chars().count() > max) {
        Err(Error::Invalid)
    } else {
        Ok(s)
    }
}

// Keep only columns needed by the transaction, not the Desktop JSON trees.
#[derive(Debug)]
pub(super) struct Message {
    id: i64,
    timestamp: i64,
    uid: Option<i64>,
    reply: Option<i64>,
    forward: Option<i64>,
    text: Option<String>,
    caption: Option<String>,
    kind: String,
    sticker: Option<String>,
    title: Option<String>,
    file: Option<String>,
    name: Option<String>,
    members: Vec<i64>,
    left: bool,
}
pub(super) fn normalize(m: &Value) -> Result<Option<Message>, Error> {
    // Desktop uses negative IDs (including reply targets) for the original
    // group's history after migration to a supergroup. Preserve that namespace.
    let Some(id) = m["id"].as_i64().filter(|id| *id != 0) else {
        return Ok(None);
    };
    if !matches!(m["type"].as_str(), Some("message" | "service")) {
        return Ok(None);
    }
    let timestamp = date(m)?;
    let service = m["type"] == "service";
    let uid = user(&m[if service { "actor_id" } else { "from_id" }]);
    let mut content = flatten(&m["text"]);
    let action = m["action"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("service");
    let media = m["media_type"].as_str();
    let kind = if service {
        match action {
            "edit_group_title" => "new_chat_title",
            "pin_message" => "pinned_message",
            "edit_group_photo" => "new_chat_photo",
            "invite_members" | "join_group_by_link" => "new_chat_members",
            "remove_members" => "left_chat_member",
            s => s,
        }
    } else if m["photo"].as_str().is_some() {
        "photo"
    } else if let Some(media) = media {
        match media {
            "audio_file" => "audio",
            "video_file" => "video",
            "voice_message" => "voice",
            "video_message" => "video_note",
            s => s,
        }
    } else if m["file"].is_string() {
        "document"
    } else if m["location_information"].is_object() {
        "location"
    } else if m["rich_message"].is_object() {
        if content.is_empty() {
            rich_text(&m["rich_message"], &mut content);
        }
        "rich_message"
    } else if m["todo_list"].is_object() {
        if content.is_empty() {
            rich_text(&m["todo_list"], &mut content);
        }
        "checklist"
    } else if m["poll"].is_object() {
        "poll"
    } else if !content.is_empty() {
        "text"
    } else if m["text"].is_string() || m["text"].is_array() {
        // A message envelope with an empty body still contributes activity.
        "unknown"
    } else {
        return Ok(None);
    };
    bounded(Some(kind), 32)?;
    let title = bounded(m["title"].as_str(), 256)?;
    let sticker = bounded(m["sticker_emoji"].as_str(), 128)?;
    let file = if media == Some("sticker") {
        m["file"].as_str().filter(|s| !s.contains(".webp"))
    } else {
        None
    };
    bounded(file, 256)?;
    let is_media = kind != "text" && !service;
    let mut members = Vec::new();
    if service
        && matches!(
            action,
            "invite_members" | "join_group_by_link" | "remove_members"
        )
    {
        members = m["members"]
            .as_array()
            .map(|a| a.iter().filter_map(user).collect())
            .unwrap_or_default();
        if members.is_empty() && action != "remove_members" {
            members.extend(uid);
        }
        members.sort_unstable();
        members.dedup();
    }
    let content = (!content.is_empty()).then_some(content);
    let (text, caption) = if is_media {
        (None, content)
    } else {
        (content, None)
    };
    Ok(Some(Message {
        id,
        timestamp,
        uid,
        reply: m["reply_to_message_id"].as_i64(),
        forward: m["forwarded_from"].as_str().and(uid),
        text,
        caption,
        kind: kind.to_owned(),
        sticker: sticker.map(str::to_owned),
        title: title.map(str::to_owned),
        file: file.map(str::to_owned),
        name: bounded(m["from"].as_str(), 256)?.map(str::to_owned),
        members,
        left: action == "remove_members",
    }))
}
impl Stats {
    /// Atomic additive import. Existing live rows, names and core users are untouched.
    pub async fn import_desktop(
        &self,
        actor: i64,
        chat: i64,
        bytes: Vec<u8>,
        max_messages: usize,
    ) -> Result<ImportCounts, Error> {
        #[cfg(test)]
        {
            self.desktop_inner(
                actor,
                chat,
                bytes,
                max_messages,
                (&self.0.search_tasks, None),
                None,
            )
            .await
        }
        #[cfg(not(test))]
        {
            self.desktop_inner(
                actor,
                chat,
                bytes,
                max_messages,
                (&self.0.search_tasks, None),
            )
            .await
        }
    }
    pub(super) async fn desktop_inner(
        &self,
        actor: i64,
        chat: i64,
        bytes: Vec<u8>,
        max_messages: usize,
        ownership: Ownership<'_>,
        #[cfg(test)] pause: Option<(&tokio::sync::Notify, &tokio::sync::Notify)>,
    ) -> Result<ImportCounts, Error> {
        if self.role(actor).await? != Role::Owner {
            return Err(Error::Forbidden);
        }
        if chat >= 0
            || max_messages == 0
            || max_messages > super::MAX_MESSAGES
            || bytes.len() > super::MAX_BYTES
        {
            return Err(Error::Invalid);
        }
        let (tasks, input) = ownership;
        // Drop an undelivered parsed export before its capacity reservation.
        let (messages, reservation) = yoink_stats_search::tracked_blocking(tasks, move || {
            Ok((super::parser::messages(&bytes, max_messages), input))
        })
        .await
        .map_err(|_| Error::Unavailable)?;
        let mut messages = messages?.into_iter();
        let mut counts = ImportCounts {
            total: messages.len() as u64,
            ..Default::default()
        };
        let batched = reservation.as_ref().is_some_and(|(input, _)| input.batched);
        let mut named = std::collections::HashSet::new();
        // Validate the entire document first. UI jobs then let health checks,
        // live ingestion and other work acquire the sole connection between commits.
        while !messages.as_slice().is_empty() {
            let mut conn = self.0.db.connection().await?;
            let tx = Transaction::new(&mut conn, TransactionBehavior::Immediate)
                .await
                .map_err(|_| Error::Database)?;
            self.import_owner(&tx, actor).await?;
            let progress = reservation
                .as_ref()
                .map(|(input, id)| super::WriteProgress::begin(input, *id, actor, counts.total));
            let mut insert = tx.prepare("INSERT INTO stats_messages(message_id,chat_id,date,from_user,reply_to_message,forward_from,text,caption,msg_type,sticker_set_name,new_chat_title,file_id,is_edited) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,0) ON CONFLICT(chat_id,message_id) DO NOTHING").await.map_err(|_| Error::Database)?;
            let started = std::time::Instant::now();
            let mut index: usize = 0;
            while !batched
                || index < 512 && started.elapsed() < std::time::Duration::from_millis(250)
            {
                let Some(message) = messages.next() else {
                    break;
                };
                if !batched && index.is_multiple_of(256) {
                    if let Some(p) = &progress {
                        p.update(index);
                    }
                    tokio::task::yield_now().await;
                }
                index += 1;
                let Some(m) = message else {
                    counts.skipped += 1;
                    counts.unsupported += 1;
                    continue;
                };
                let inserted = insert
                    .execute((
                        m.id,
                        chat,
                        m.timestamp,
                        m.uid,
                        m.reply,
                        m.forward,
                        m.text,
                        m.caption,
                        m.kind,
                        m.sticker,
                        m.title,
                        m.file,
                    ))
                    .await
                    .map_err(|_| Error::Database)?;
                if inserted == 0 {
                    counts.skipped += 1;
                    counts.duplicates += 1;
                    continue;
                }
                counts.inserted += 1;
                if let (Some(uid), Some(name)) = (m.uid, m.name)
                    && named.insert(uid)
                {
                    query("INSERT INTO stats_user_names(user_id,date,display_name) SELECT ?,?,? WHERE NOT EXISTS(SELECT 1 FROM stats_user_names WHERE user_id=?)")
                    .bind(uid).bind(Utc::now().timestamp_micros()).bind(name).bind(uid).execute(&*tx).await?;
                }
                let event = if m.left { "left" } else { "joined" };
                for member in m.members {
                    tokio::task::yield_now().await;
                    let added = query("INSERT INTO stats_user_events(message_id,chat_id,user_id,date,event) SELECT ?,?,?,?,? WHERE NOT EXISTS(SELECT 1 FROM stats_user_events WHERE message_id=? AND chat_id=? AND user_id=? AND event=?)")
                    .bind(m.id).bind(chat).bind(member).bind(m.timestamp).bind(event)
                    .bind(m.id).bind(chat).bind(member).bind(event).execute(&*tx).await?;
                    counts.events += added.rows_affected();
                }
                #[cfg(test)]
                if counts.inserted == 1
                    && let Some((entered, release)) = pause
                {
                    entered.notify_one();
                    release.notified().await;
                }
            }
            self.import_owner(&tx, actor).await?;
            drop(insert);
            tx.commit().await.map_err(|_| Error::Database)?;
            if let Some(p) = progress {
                p.committed(counts);
            }
            drop(conn);
            if !messages.as_slice().is_empty() {
                tokio::task::yield_now().await;
            }
        }
        Ok(counts)
    }
    async fn import_owner(&self, conn: &turso::Connection, actor: i64) -> Result<(), Error> {
        let snapshot = self
            .0
            .identity
            .snapshot_in_transaction(conn, actor, None)
            .await
            .map_err(|_| Error::Database)?
            .ok_or(Error::Forbidden)?;
        if snapshot.principal.role != Role::Owner || snapshot.principal.is_blocked(Utc::now()) {
            return Err(Error::Forbidden);
        }
        Ok(())
    }
}
