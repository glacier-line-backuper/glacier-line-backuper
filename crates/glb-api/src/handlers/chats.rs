//! Chats, messages, search, import and export.

use super::transcripts::{Origin, Transcript, store_transcript};
use super::{SaveToDownloadsResponse, attachment_disposition, non_blank};
use crate::error::ApiError;
use crate::{AppState, blocking};
use anyhow::{Context, Result};
use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use chrono::{FixedOffset, Local, NaiveDate};
use glb_collector_txt::{ParseOptions, parse_line_txt};
use glb_model::{
    ChatInfo, ChatLinkItem, ChatSummary, ImportResult, MessageRecord, NoteHit, Reading,
    ReadingMethod, ReadingPlatform, ReadingRun, ReadingSource, SearchHit,
};
use glb_store::{BackupStore, DataExportFormat, DateRange, MessageWindow, SearchFilter};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Seek, SeekFrom};
use tokio_util::io::ReaderStream;

pub(crate) async fn list(
    State(state): State<AppState>,
) -> Result<Json<Vec<ChatSummary>>, ApiError> {
    Ok(Json(state.with_store(|store| store.list_chats()).await?))
}

pub(crate) async fn get(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
) -> Result<Json<ChatInfo>, ApiError> {
    state
        .with_store(move |store| store.get_chat(&chat_id))
        .await?
        .map(Json)
        .ok_or_else(ApiError::chat_not_found)
}

/// At most one of the positions is used; without any, the latest messages are returned.
#[derive(Deserialize)]
pub(crate) struct MessagesQuery {
    before_seq: Option<u64>,
    after_seq: Option<u64>,
    around_seq: Option<u64>,
    around_id: Option<String>,
    limit: Option<usize>,
}

pub(crate) async fn messages(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    Query(q): Query<MessagesQuery>,
) -> Result<Json<Vec<MessageRecord>>, ApiError> {
    let limit = q.limit.unwrap_or(300);
    let around_id = non_blank(q.around_id);
    let messages = state
        .with_store(move |store| {
            let resolved_around = match around_id {
                Some(ref id) => store.message_seq_by_id(&chat_id, id)?.or(q.around_seq),
                None => q.around_seq,
            };
            let window = match (resolved_around, q.before_seq, q.after_seq) {
                (Some(seq), _, _) => MessageWindow::Around(seq),
                (_, Some(seq), _) => MessageWindow::Before(seq),
                (_, _, Some(seq)) => MessageWindow::After(seq),
                _ => MessageWindow::Latest,
            };
            store.query_messages(&chat_id, window, limit)
        })
        .await?;
    Ok(Json(messages))
}

/// What is known of the readings of a chat: which source read it when and how far, and the
/// messages the sources disagree on.
#[derive(Serialize)]
pub(crate) struct ChatReadings {
    runs: Vec<ReadingRun>,
    differing: Vec<MessageRecord>,
}

pub(crate) async fn readings(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
) -> Result<Json<ChatReadings>, ApiError> {
    Ok(Json(
        state
            .with_store(move |store| {
                Ok(ChatReadings {
                    runs: store.reading_runs(&chat_id)?,
                    differing: store.differing_messages(&chat_id, 2000)?,
                })
            })
            .await?,
    ))
}

#[derive(Deserialize)]
pub(crate) struct LinksQuery {
    limit: Option<usize>,
}

pub(crate) async fn links(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    Query(q): Query<LinksQuery>,
) -> Result<Json<Vec<ChatLinkItem>>, ApiError> {
    let limit = q.limit.unwrap_or(200);
    let links = state
        .with_store(move |store| store.list_chat_links(&chat_id, limit))
        .await?;
    Ok(Json(links))
}

#[derive(Deserialize)]
pub(crate) struct SearchQuery {
    #[serde(default)]
    q: String,
    chat_id: Option<String>,
    msg_type: Option<String>,
    date_from: Option<String>,
    date_to: Option<String>,
    limit: Option<usize>,
}

impl SearchQuery {
    fn filter(&self) -> SearchFilter<'_> {
        SearchFilter {
            query: &self.q,
            chat_id: self.chat_id.as_deref().filter(|id| !id.is_empty()),
            msg_type: self.msg_type.as_deref(),
            date_from: self.date_from.as_deref(),
            date_to: self.date_to.as_deref(),
        }
    }
}

pub(crate) async fn search(
    State(state): State<AppState>,
    Query(q): Query<SearchQuery>,
) -> Result<Json<Vec<SearchHit>>, ApiError> {
    let hits = state
        .with_store(move |store| store.search_messages(q.filter(), q.limit.unwrap_or(100)))
        .await?;
    Ok(Json(hits))
}

/// The notes a search finds. They are no messages, so they are told apart.
pub(crate) async fn search_notes(
    State(state): State<AppState>,
    Query(q): Query<SearchQuery>,
) -> Result<Json<Vec<NoteHit>>, ApiError> {
    let limit = q.limit.unwrap_or(100);
    let hits = state
        .with_store(move |store| store.search_notes(q.filter(), limit))
        .await?;
    Ok(Json(hits))
}

#[derive(Deserialize)]
pub(crate) struct ImportTxtRequest {
    pub(crate) content: String,
    pub(crate) filename: Option<String>,
    pub(crate) chat_title: Option<String>,
    /// How many minutes the clock the times were written by is ahead of world time, where
    /// that is not this computer's.
    #[serde(default)]
    pub(crate) utc_offset_minutes: Option<i32>,
    /// The LINE that wrote it, where the reader had it written.
    #[serde(skip)]
    pub(crate) read_on: Option<ReadingPlatform>,
}

pub(crate) async fn import_txt(
    State(state): State<AppState>,
    Json(req): Json<ImportTxtRequest>,
) -> Result<Json<ImportResult>, ApiError> {
    let result = take_transcript(&state, req, Vec::new()).await?;
    // Only a chat that is excluded gives none, and here none is.
    Ok(Json(result.ok_or_else(ApiError::chat_not_found)?))
}

/// Take a chat transcript into the backup, in one of LINE's text formats or in that of a program
/// that reads the window: only messages that are not there yet are added, and of the others it
/// is noted what this source says. Nothing comes of a chat that is called one of `excluded` here.
/// Used for files the user imports and for what the reader of
/// the LINE app hands over.
pub(crate) async fn take_transcript(
    state: &AppState,
    req: ImportTxtRequest,
    excluded: Vec<String>,
) -> Result<Option<ImportResult>, ApiError> {
    let collector = state.collector();
    if Transcript::is_one(&req.content) {
        let own_name = non_blank(collector.status().config.self_display_name);
        let transcript = Transcript::parse(&req.content)
            .map_err(|error| ApiError::from(error).into_bad_request())?;
        let origin = Origin {
            own_name,
            title: non_blank(req.chat_title),
            clock: clock_of(req.utc_offset_minutes),
            just_read: false,
            excluded,
            screens: Vec::new(),
        };
        return state
            .with_store(move |store| {
                let stored = store_transcript(store, &transcript, origin)?;
                Ok(stored.map(|stored| {
                    collector.resolve_history_gaps_verified(
                        &stored.result.chat_id,
                        &stored.existing,
                        &stored.records,
                    );
                    stored.result
                }))
            })
            .await;
    }
    let store = state.store();
    let read_on = req.read_on;
    let mut parsed = blocking(move || parse_import(&store, req))
        .await
        .map_err(ApiError::into_bad_request)?;
    state
        .with_store(move |store| {
            let read_at = Local::now().fixed_offset();
            let source: ReadingSource = if parsed.incomplete {
                ReadingMethod::UiTree.into()
            } else {
                ReadingMethod::TxtExport.into()
            };
            if parsed.incomplete {
                for message in &mut parsed.messages {
                    message.readings = vec![Reading::new(source, Some(read_at))];
                }
            }
            // A chat of the same name may be another one: those without members all have one.
            let found = store.match_chat(&parsed.chat.title, &parsed.messages)?;
            let (chat_id, title, by_name_only) = (found.chat_id, found.title, found.by_name_only);
            if excluded.contains(&title) {
                return Ok(None);
            }
            for message in &mut parsed.messages {
                message.chat_id = chat_id.clone();
            }
            parsed.chat.chat_id = chat_id;
            parsed.chat.title = title;

            let existing = store.read_messages_jsonl_on_disk(&parsed.chat.chat_id)?;
            let records = parsed.messages.clone();
            let mut res = store.ingest_chat_messages(parsed.chat, parsed.messages)?;
            collector.resolve_history_gaps_verified(&res.chat_id, &existing, &records);
            if let (Some(first), Some(last)) = (records.first(), records.last())
                && res.left_out_count == 0
            {
                // Up to the day it was saved the file has everything.
                let saved = parsed
                    .saved_on
                    .and_then(|day| day.and_hms_opt(0, 0, 0))
                    .and_then(|at| at.and_local_timezone(*last.timestamp.offset()).single());
                // A computer writes what LINE has there, which may be less than the phone has.
                let is_of_some_computer = parsed.from_a_computer && read_on.is_none();
                res.coverage = store.record_reading_run(
                    &res.chat_id,
                    ReadingRun {
                        source: ReadingSource {
                            platform: read_on.or(source.platform),
                            ..source
                        },
                        read_at,
                        from: first.timestamp,
                        to: saved.map_or(last.timestamp, |saved| saved.max(last.timestamp)),
                        messages: records.len(),
                        reached_start: (parsed.incomplete || is_of_some_computer).then_some(false),
                        ended: is_of_some_computer.then(|| "this_computer".to_string()),
                        gaps: Vec::new(),
                        gaps_elsewhere: 0,
                        by_name_only,
                    },
                )?;
            }
            Ok(Some(res))
        })
        .await
}

fn clock_of(minutes: Option<i32>) -> Option<FixedOffset> {
    minutes.and_then(|minutes| FixedOffset::east_opt(minutes * 60))
}

fn parse_import(
    store: &BackupStore,
    req: ImportTxtRequest,
) -> Result<glb_collector_txt::ParsedTxtChat> {
    let mut opts = ParseOptions {
        chat_title: non_blank(req.chat_title),
        tz_offset: clock_of(req.utc_offset_minutes),
        ..Default::default()
    };
    let parsed = parse_line_txt(&req.content, req.filename.as_deref(), &opts)?;

    // In space-separated exports a name like "John Wang" can only be told apart from the message
    // if it is known, e.g. from automatic backups of the same chat.
    if let Some(chat) = store.get_chat(&parsed.chat.chat_id)? {
        opts.member_hints = chat
            .members
            .into_iter()
            .map(|member| member.display_name)
            .filter(|name| name.contains(' '))
            .collect();
    }
    if opts.member_hints.is_empty() {
        return Ok(parsed);
    }
    parse_line_txt(&req.content, req.filename.as_deref(), &opts)
}

#[derive(Deserialize)]
pub(crate) struct ExportOptions {
    /// Display name of the user, whose messages appear on the right-hand side.
    self_sender: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct HtmlExport {
    filename: String,
    html: String,
}

pub(crate) async fn export_html(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    Query(opts): Query<ExportOptions>,
) -> Result<Json<HtmlExport>, ApiError> {
    state
        .with_store(move |store| store.export_chat_html(&chat_id, opts.self_sender.as_deref()))
        .await?
        .map(|(filename, html)| Json(HtmlExport { filename, html }))
        .ok_or_else(ApiError::chat_not_found)
}

#[derive(Deserialize)]
pub(crate) struct DataExportQuery {
    /// `csv` or `json`.
    format: String,
    /// Inclusive `YYYY-MM-DD` bounds; blank or missing means unbounded.
    date_from: Option<String>,
    date_to: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct DataExport {
    filename: String,
    content: String,
}

fn parse_export_date(value: Option<String>) -> Result<Option<NaiveDate>, ApiError> {
    non_blank(value)
        .map(|text| {
            NaiveDate::parse_from_str(&text, "%Y-%m-%d")
                .map_err(|_| ApiError::bad_request(format!("日期格式須為 YYYY-MM-DD：{text}")))
        })
        .transpose()
}

pub(crate) async fn export_data(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    Query(q): Query<DataExportQuery>,
) -> Result<Json<DataExport>, ApiError> {
    let format = DataExportFormat::from_name(&q.format)
        .ok_or_else(|| ApiError::bad_request("匯出格式須為 csv 或 json"))?;
    let range = DateRange {
        from: parse_export_date(q.date_from)?,
        to: parse_export_date(q.date_to)?,
    };
    if let (Some(from), Some(to)) = (range.from, range.to)
        && from > to
    {
        return Err(ApiError::bad_request("起始日期不可晚於結束日期"));
    }
    state
        .with_store(move |store| store.export_chat_data(&chat_id, format, range))
        .await?
        .map(|(filename, content)| Json(DataExport { filename, content }))
        .ok_or_else(ApiError::chat_not_found)
}

/// Write the ZIP export to an anonymous temporary file: with media it may not fit into memory.
async fn build_zip(
    state: &AppState,
    chat_id: String,
    opts: ExportOptions,
) -> Result<(String, File), ApiError> {
    state
        .with_store(move |store| {
            let mut file = tempfile::tempfile().context("無法建立暫存檔")?;
            let name = store.export_chat_zip(&chat_id, opts.self_sender.as_deref(), &mut file)?;
            file.seek(SeekFrom::Start(0))?;
            Ok(name.map(|name| (name, file)))
        })
        .await?
        .ok_or_else(ApiError::chat_not_found)
}

pub(crate) async fn export_zip(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    Query(opts): Query<ExportOptions>,
) -> Result<Response, ApiError> {
    let (filename, file) = build_zip(&state, chat_id, opts).await?;
    let size = file.metadata().map_err(anyhow::Error::from)?.len();
    let body = Body::from_stream(ReaderStream::new(tokio::fs::File::from_std(file)));
    let mut resp = body.into_response();
    let headers = resp.headers_mut();
    headers.insert(header::CONTENT_TYPE, "application/zip".parse().unwrap());
    headers.insert(header::CONTENT_LENGTH, size.into());
    headers.insert(
        header::CONTENT_DISPOSITION,
        attachment_disposition(&filename),
    );
    Ok(resp)
}

pub(crate) async fn save_zip(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    Json(opts): Json<ExportOptions>,
) -> Result<Json<SaveToDownloadsResponse>, ApiError> {
    if state.host.is_none() {
        return Ok(Json(None.into()));
    }
    let (filename, mut file) = build_zip(&state, chat_id, opts).await?;
    let saved = state
        .with_host(move |host| host.save_to_downloads(&filename, &mut file))
        .await?;
    Ok(Json(saved.into()))
}
