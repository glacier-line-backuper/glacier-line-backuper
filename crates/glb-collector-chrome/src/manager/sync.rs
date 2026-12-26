//! One incremental backup pass over the selected chats.

use super::{ChatListSnapshot, CollectorManager, is_chat_selected, persist};
use crate::dom::{LinePage, RemoteChat, RoomMediaOpts};
use crate::records::{ExtractedAvatar, ExtractedRoom, RoomRecords, build_records_with_meta};
use crate::session::LineBrowserSession;
use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{Local, Utc};
use glb_collector_txt::{derive_txt_chat_id, derive_txt_sender_id};
use glb_model::{
    ChatSummary, CollectorConfig, CollectorPhase, HistoryGap, MessageRecord, MessageType, Sender,
    SyncSummary, ext_for_mime, sniff_mime_from_bytes, strip_file_size_suffix,
};
use glb_store::{BackupStore, ChatIdentity, IngestOutcome, MediaUpload, MessageWindow};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::sleep;
use tracing::{info, warn};

/// Pages scrolled upward to connect a capture with the stored history during regular syncs.
const MAX_SCROLL_PAGES: usize = 6;
/// Pages scrolled upward when explicitly retrying an unanchored `HistoryGap`.
const DEEP_RETRY_SCROLL_PAGES: usize = 24;
/// Recent messages checked for media that could not be fetched earlier.
const MEDIA_BACKFILL_WINDOW: usize = 15;
/// Expired media never becomes available; stop reopening an unchanged chat for it.
const MAX_MEDIA_ATTEMPTS: u8 = 3;

/// Settings that stay fixed for the duration of one pass.
struct SyncContext {
    config: CollectorConfig,
    media_opts: RoomMediaOpts,
    self_name: String,
    is_scheduled: bool,
    stored_chats: Vec<ChatSummary>,
}

enum ChatOutcome {
    Synced {
        appended: usize,
        media_saved: usize,
        unsent: usize,
        gap_detected: bool,
    },
    Unchanged,
    DeferredUnread,
}

/// RAII guard ensuring `CollectorPhase::Syncing` and `current_sync_chat` are always reset to
/// `CollectorPhase::LoggedIn` even if the calling async task is cancelled/dropped mid-await.
struct SyncPhaseGuard<'a>(&'a CollectorManager);

impl Drop for SyncPhaseGuard<'_> {
    fn drop(&mut self) {
        let mut st = self.0.write_state();
        st.current_sync_chat = None;
        if st.phase == CollectorPhase::Syncing {
            st.phase = CollectorPhase::LoggedIn;
        }
    }
}

fn room_media_opts(cfg: &CollectorConfig) -> RoomMediaOpts {
    RoomMediaOpts {
        save_stickers: cfg.save_stickers,
        download_thumbnails: cfg.auto_download_media && cfg.auto_download_thumbnails,
        download_images: cfg.auto_download_media && cfg.auto_download_images,
        download_videos: cfg.auto_download_media && cfg.auto_download_videos,
        download_files: cfg.auto_download_media && cfg.auto_download_files,
        download_stickers: cfg.save_stickers
            && cfg.auto_download_media
            && cfg.auto_download_stickers,
    }
}

impl CollectorManager {
    /// Execute a manual incremental backup pass across selected chat rooms right now
    /// (unread chats are also backed up immediately).
    pub async fn run_sync_now(&self) -> Result<SyncSummary> {
        self.run_sync_with_mode(false).await
    }

    pub(super) async fn run_sync_with_mode(&self, is_scheduled: bool) -> Result<SyncSummary> {
        if self.store.is_locked() {
            bail!("備份資料庫已加密鎖定，請先輸入密碼解鎖");
        }
        let _op = self.op_lock.lock().await;
        {
            let mut st = self.write_state();
            if st.phase != CollectorPhase::LoggedIn {
                bail!("請先掃碼登入 LINE 才能執行自動備份");
            }
            if !st.config.select_all_chats && st.config.selected_chat_titles.is_empty() {
                let msg = "請至少勾選一個要備份的聊天室（或開啟「全選所有聊天室」）";
                st.error_message = Some(msg.to_string());
                bail!("{msg}");
            }
            st.phase = CollectorPhase::Syncing;
            st.error_message = None;
            st.current_sync_chat = None;
        }
        let phase_guard = SyncPhaseGuard(self);

        let result = self.sync_all_chats(is_scheduled).await;

        let still_syncing = self.phase() == CollectorPhase::Syncing;
        drop(phase_guard);

        let mut st = self.write_state();
        match &result {
            Ok(summary) => {
                st.last_failure = None;
                st.last_sync = Some(summary.clone());
                persist(&self.paths.last_sync, summary);
            }
            Err(err) => {
                let failures = st.last_failure.map_or(0, |(_, n)| n) + 1;
                st.last_failure = Some((Local::now().fixed_offset(), failures));
                if still_syncing {
                    st.error_message = Some(format!("{err:#}"));
                }
            }
        }
        result
    }

    async fn sync_all_chats(&self, is_scheduled: bool) -> Result<SyncSummary> {
        let mut guard = self.session.lock().await;
        let sess = self.ensure_session(&mut guard).await?;
        let result = self.sync_on_page(sess, is_scheduled).await;
        if result.is_ok()
            && let Err(err) = sess.save_cookies(&self.paths.cookies).await
        {
            warn!("Failed to save LINE session: {err:#}");
        }
        let _ = sess.park_idle().await;
        result
    }

    async fn sync_on_page(
        &self,
        sess: &LineBrowserSession,
        is_scheduled: bool,
    ) -> Result<SyncSummary> {
        let page = self.open_logged_in_page(sess).await?;
        let remote_chats = page.chat_list().await?;
        let (ctx, mut snapshots) = {
            let mut st = self.write_state();
            if remote_chats.is_empty() && !st.chat_snapshots.is_empty() {
                bail!("讀不到 LINE 聊天室列表，可能是 LINE 介面已更新，請嘗試更新規則包");
            }
            st.cached_remote_chats = remote_chats.clone();
            let self_name = st
                .config
                .self_display_name
                .clone()
                .or_else(|| st.account_name.clone())
                .unwrap_or_else(|| "本人".to_string());
            let config = st.config.clone();
            let media_opts = room_media_opts(&config);
            let ctx = SyncContext {
                config,
                media_opts,
                self_name,
                is_scheduled,
                stored_chats: self.store.list_chats()?,
            };
            (ctx, st.chat_snapshots.clone())
        };
        if (ctx.media_opts.download_images
            || ctx.media_opts.download_videos
            || ctx.media_opts.download_files)
            && let Err(err) = sess.configure_download_dir(&self.paths.downloads).await
        {
            warn!("Original media / file attachments cannot be downloaded: {err:#}");
        }

        let mut summary = SyncSummary {
            finished_at: Local::now().fixed_offset(),
            chats_synced: 0,
            chats_skipped_unchanged: 0,
            chats_deferred_unread: 0,
            chats_failed: 0,
            messages_appended: 0,
            images_saved: 0,
            unsent_detected: 0,
            history_gaps_detected: 0,
        };
        let mut last_error = None;

        for remote in &remote_chats {
            if !is_chat_selected(&ctx.config, &remote.title) {
                continue;
            }
            if self.phase() != CollectorPhase::Syncing {
                bail!("備份已中止");
            }
            let snapshot = snapshots.get(&remote.title);
            match self.sync_chat(&ctx, &page, remote, snapshot).await {
                Ok((ChatOutcome::Unchanged, _)) => summary.chats_skipped_unchanged += 1,
                Ok((ChatOutcome::DeferredUnread, _)) => summary.chats_deferred_unread += 1,
                Ok((
                    ChatOutcome::Synced {
                        appended,
                        media_saved,
                        unsent,
                        gap_detected,
                    },
                    snapshot,
                )) => {
                    summary.chats_synced += 1;
                    summary.messages_appended += appended;
                    summary.images_saved += media_saved;
                    summary.unsent_detected += unsent;
                    summary.history_gaps_detected += usize::from(gap_detected);
                    if let Some(snapshot) = snapshot {
                        // Saved per chat, so an interrupted pass does not start over.
                        snapshots.insert(remote.title.clone(), snapshot);
                        persist(&self.paths.snapshots, &snapshots);
                        self.write_state().chat_snapshots = snapshots.clone();
                    }
                    pause_between(600, 950).await;
                }
                Err(err) => {
                    warn!("Failed to back up a chat: {err:#}");
                    summary.chats_failed += 1;
                    last_error = Some(err.context(format!("聊天室「{}」備份失敗", remote.title)));
                    if !sess.is_alive().await {
                        break;
                    }
                }
            }
        }

        // One broken chat must not hide the others, but a pass without any success has failed.
        if let Some(err) = last_error
            && summary.chats_synced + summary.chats_skipped_unchanged == 0
        {
            return Err(err);
        }
        summary.finished_at = Local::now().fixed_offset();
        Ok(summary)
    }

    async fn sync_chat(
        &self,
        ctx: &SyncContext,
        page: &LinePage,
        remote: &RemoteChat,
        snapshot: Option<&ChatListSnapshot>,
    ) -> Result<(ChatOutcome, Option<ChatListSnapshot>)> {
        // Opening a chat marks it as read on the phone, so leave unread chats to the user.
        if ctx.is_scheduled && ctx.config.preserve_unread_badge && remote.unread_count > 0 {
            return Ok((ChatOutcome::DeferredUnread, None));
        }

        // With several chats of one title, the list entry and the stored snapshot may belong to
        // different chats, so nothing is concluded from comparing them.
        let title_is_unique = remote.same_title_count <= 1;
        let unchanged = snapshot.filter(|s| {
            title_is_unique
                && remote.unread_count == 0
                && s.preview == remote.preview
                && s.date_label == remote.date_label
        });
        let media_attempts = unchanged.map_or(0, |s| s.media_attempts);
        let known_id = ctx.chat_id_for(&remote.title);
        let wants_media = ctx.media_opts.any_media_enabled()
            && media_attempts < MAX_MEDIA_ATTEMPTS
            && match &known_id {
                Some(id) => self
                    .store
                    .query_messages(id, MessageWindow::Latest, MEDIA_BACKFILL_WINDOW)?
                    .iter()
                    .any(|m| lacks_media_for_opts(m, ctx.media_opts)),
                None => false,
            };
        if known_id.is_some() && unchanged.is_some() && !wants_media {
            return Ok((ChatOutcome::Unchanged, None));
        }

        self.write_state().current_sync_chat = Some(remote.title.clone());
        if !page.open_chat(&remote.title).await? {
            bail!("在列表中找不到聊天室");
        }
        // Let messages and images finish rendering.
        pause_between(1150, 1500).await;

        let (records, avatars, history, gap) = self
            .capture_room(ctx, page, remote, MAX_SCROLL_PAGES)
            .await?;
        let chat_id = records.chat.chat_id.clone();
        if records.messages.is_empty() {
            // A chat with stored messages cannot be empty: the page did not render.
            if !history.is_empty() {
                bail!("聊天室畫面沒有顯示任何訊息");
            }
            return Ok((ChatOutcome::Unchanged, None));
        }

        let gap_detected = gap.is_some_and(|g| self.record_history_gap(g));

        let RoomRecords {
            chat,
            messages,
            media,
        } = records;
        let members = chat.members.clone();
        let captured = messages.clone();
        let outcome = self
            .with_store(move |store| store.ingest_with_mapping(chat, messages))
            .await?;
        let (appended, unsent) = (outcome.result.appended_count, outcome.result.unsent_count);

        self.save_extracted_avatars(&members, avatars).await;

        let mut media_saved = 0;
        if ctx.media_opts.any_media_enabled() && (appended > 0 || wants_media) {
            media_saved += self
                .attach_captured_media(page, &chat_id, &captured, media, &outcome, ctx.media_opts)
                .await?;
            if ctx.media_opts.download_files {
                media_saved += self.download_files(page, &chat_id, appended).await?;
            }
        }

        let snapshot = ChatListSnapshot {
            preview: remote.preview.clone(),
            date_label: remote.date_label.clone(),
            media_attempts: if wants_media && media_saved == 0 {
                media_attempts + 1
            } else {
                0
            },
        };
        let outcome = ChatOutcome::Synced {
            appended,
            media_saved,
            unsent,
            gap_detected,
        };
        Ok((outcome, title_is_unique.then_some(snapshot)))
    }

    /// Explicitly retry bridging an unanchored `HistoryGap` for `chat_id` by opening the chat in
    /// Chrome and scrolling up to `DEEP_RETRY_SCROLL_PAGES` (24 pages), backfilling middle holes
    /// together with captured images and file attachments. Returns `(bridged, backfilled_count)`.
    pub async fn retry_history_gap(&self, chat_id: &str) -> Result<(bool, usize)> {
        if self.store.is_locked() {
            bail!("備份資料庫已加密鎖定，請先輸入密碼解鎖");
        }
        let _op = self.op_lock.lock().await;
        let (target_title, target_gaps, self_name, media_opts) = {
            let mut st = self.write_state();
            if st.phase != CollectorPhase::LoggedIn {
                bail!("請先掃碼登入 LINE 才能執行歷史缺口深度回溯");
            }
            let matching: Vec<HistoryGap> = st
                .history_gaps
                .iter()
                .filter(|g| g.chat_id == chat_id)
                .cloned()
                .collect();
            let Some(first_gap) = matching.first() else {
                return Ok((true, 0));
            };
            let title = first_gap.chat_title.clone();
            let self_name = st
                .config
                .self_display_name
                .clone()
                .or_else(|| st.account_name.clone())
                .unwrap_or_else(|| "本人".to_string());
            let media_opts = room_media_opts(&st.config);
            st.phase = CollectorPhase::Syncing;
            st.error_message = None;
            st.current_sync_chat = Some(title.clone());
            (title, matching, self_name, media_opts)
        };
        let phase_guard = SyncPhaseGuard(self);

        let cid_for_history = chat_id.to_string();
        let existing_before = self
            .with_store(move |store| store.read_messages_jsonl_on_disk(&cid_for_history))
            .await?;

        let run = {
            let mut guard = self.session.lock().await;
            let sess = self.ensure_session(&mut guard).await?;
            let res = self
                .retry_gap_on_page(
                    sess,
                    chat_id,
                    &target_title,
                    &target_gaps,
                    &existing_before,
                    &self_name,
                    media_opts,
                )
                .await;
            // Always navigate away from the open chat room so incoming messages are never marked read.
            let _ = sess.park_idle().await;
            res
        };

        let still_syncing = self.phase() == CollectorPhase::Syncing;
        drop(phase_guard);

        if let Err(ref err) = run
            && still_syncing
        {
            self.write_state().error_message = Some(format!("{err:#}"));
        }
        run
    }

    #[allow(clippy::too_many_arguments)]
    async fn retry_gap_on_page(
        &self,
        sess: &LineBrowserSession,
        chat_id: &str,
        target_title: &str,
        target_gaps: &[HistoryGap],
        existing_before: &[MessageRecord],
        self_name: &str,
        media_opts: RoomMediaOpts,
    ) -> Result<(bool, usize)> {
        if (media_opts.download_images || media_opts.download_videos || media_opts.download_files)
            && let Err(err) = sess.configure_download_dir(&self.paths.downloads).await
        {
            warn!("File attachments cannot be downloaded during gap retry: {err:#}");
        }
        let page = self.open_logged_in_page(sess).await?;
        // Switch from the default Friends tab to the Chats tab before looking up `target_title`:
        let listed = page.chat_list().await?;
        if !page.open_chat(target_title).await? {
            bail!("在 LINE 聊天室列表中找不到「{target_title}」");
        }
        pause_between(1150, 1500).await;

        // The chat is opened by its title, but the messages go into `chat_id`: make sure the room
        // on screen really is that chat before anything is written.
        let first_room = page
            .extract_room_with_opts(target_title, media_opts)
            .await?;
        let opened_mid = first_room
            .room_mid
            .as_deref()
            .map(str::trim)
            .filter(|mid| !mid.is_empty())
            .map(str::to_string);
        let title_count = listed
            .iter()
            .find(|c| c.title.trim() == target_title.trim())
            .map_or(1, |c| c.same_title_count);
        let lookup_title = target_title.to_string();
        let lookup_mid = opened_mid.clone();
        let wanted = ChatIdentity::Known(chat_id.to_string());
        let is_target = self
            .with_store(move |store| {
                let by_title = store.identify_chat(lookup_mid.as_deref(), &lookup_title)?;
                if title_count <= 1 {
                    return Ok(by_title == wanted);
                }
                // Several chats share the title: only the room ID can confirm which one this is.
                Ok(by_title == wanted
                    && lookup_mid.is_some_and(|mid| {
                        store.chat_id_for_room_mid(&mid).ok().flatten().as_deref()
                            == Some(chat_id_of(&wanted))
                    }))
            })
            .await?;
        if !is_target {
            bail!(
                "無法確認畫面上開啟的「{target_title}」就是要補齊的聊天室（可能有同名聊天室），為避免寫入錯誤的聊天室，已取消"
            );
        }

        let cid = chat_id.to_string();
        let to_records = |room: ExtractedRoom| {
            let title = match room.title.trim() {
                "" => target_title.trim(),
                t => t,
            };
            let avatars = room.avatars;
            (
                build_records_with_meta(&cid, title, self_name, room.room_mid, room.items),
                avatars,
            )
        };

        let all_bridged = |records: &RoomRecords| {
            !records.messages.is_empty()
                && target_gaps.iter().all(|g| {
                    glb_dedup::is_gap_bridged_by_slice(
                        existing_before,
                        &records.messages,
                        g.after_timestamp,
                        g.before_timestamp,
                    )
                })
        };

        let (mut records, mut avatars) = to_records(first_room);
        for _ in 0..DEEP_RETRY_SCROLL_PAGES {
            if self.phase() != CollectorPhase::Syncing {
                bail!("備份已中止");
            }
            if all_bridged(&records) || !page.scroll_room_up().await? {
                break;
            }
            sleep(Duration::from_millis(950)).await;
            let (next, next_avatars) = to_records(
                page.extract_room_with_opts(target_title, media_opts)
                    .await?,
            );
            if next.messages.len() <= records.messages.len() {
                break;
            }
            records = next;
            if !next_avatars.is_empty() {
                avatars = next_avatars;
            }
        }

        if records.messages.is_empty() {
            return Ok((false, 0));
        }
        let RoomRecords {
            chat,
            messages,
            media,
        } = records;
        let members = chat.members.clone();
        let captured = messages.clone();
        let outcome = self
            .with_store(move |store| store.ingest_history_backfill(chat, messages))
            .await?;

        self.save_extracted_avatars(&members, avatars).await;

        if media_opts.any_media_enabled() && outcome.result.appended_count > 0 {
            let _ = self
                .attach_captured_media(&page, chat_id, &captured, media, &outcome, media_opts)
                .await?;
            if media_opts.download_files {
                let _ = self.download_files(&page, chat_id, captured.len()).await?;
            }
        }

        let _ = self.resolve_history_gaps_verified(chat_id, existing_before, &captured);
        let remaining = self
            .read_state()
            .history_gaps
            .iter()
            .filter(|g| g.chat_id == chat_id)
            .count();
        Ok((remaining == 0, outcome.result.backfilled_count))
    }

    /// Capture the open room, scrolling up until it connects with the stored history. Returns the
    /// captured records, sender avatars, and stored history.
    async fn capture_room(
        &self,
        ctx: &SyncContext,
        page: &LinePage,
        remote: &RemoteChat,
        max_scroll_pages: usize,
    ) -> Result<(
        RoomRecords,
        Vec<ExtractedAvatar>,
        Vec<MessageRecord>,
        Option<HistoryGap>,
    )> {
        let initial_room = page
            .extract_room_with_opts(&remote.title, ctx.media_opts)
            .await?;
        let resolved_title = match initial_room.title.trim() {
            "" => remote.title.trim().to_string(),
            t => t.to_string(),
        };
        let room_mid = initial_room
            .room_mid
            .as_deref()
            .map(str::trim)
            .filter(|mid| !mid.is_empty())
            .map(str::to_string);
        if remote.same_title_count > 1 && room_mid.is_none() {
            bail!(
                "列表中有 {} 個名稱相同的聊天室，且無法取得聊天室識別碼；為避免把不同聊天室的訊息混在一起，本次略過",
                remote.same_title_count
            );
        }
        let room_mid_lookup = room_mid.clone();
        let title_lookup = resolved_title.clone();
        let identity = self
            .with_store(move |store| store.identify_chat(room_mid_lookup.as_deref(), &title_lookup))
            .await?;
        let chat_id = match (identity, &room_mid) {
            (ChatIdentity::Known(id), _) => id,
            (ChatIdentity::New, _) => derive_txt_chat_id(&resolved_title),
            // Another room already uses the ID derived from this title.
            (ChatIdentity::SameTitleOtherRoom, Some(mid)) => derive_room_chat_id(mid),
            (ChatIdentity::SameTitleOtherRoom | ChatIdentity::Ambiguous, _) => bail!(
                "備份中已有多個名為「{resolved_title}」的聊天室，無法確定這是哪一個；為避免混入其他聊天室，本次略過"
            ),
        };

        let to_records = |room: ExtractedRoom| {
            let title = match room.title.trim() {
                "" => remote.title.trim(),
                title => title,
            };
            let avatars = room.avatars;
            (
                build_records_with_meta(&chat_id, title, &ctx.self_name, room.room_mid, room.items),
                avatars,
            )
        };

        let (mut records, mut avatars) = to_records(initial_room);
        let cid_hist = chat_id.clone();
        let history = self
            .with_store(move |store| store.read_messages_jsonl_on_disk(&cid_hist))
            .await?;
        let Some(newest_stored) = history.last().map(|m| m.timestamp) else {
            return Ok((records, avatars, history, None));
        };

        // Require an actual content or authoritative-ID anchor match (never timestamp comparison
        // alone): minute-rounded DOM timestamps or clock skew could otherwise look `<= newest_stored`
        // while messages in between were still uncaptured.
        let has_verified_anchor = |records: &RoomRecords| {
            !records.messages.is_empty()
                && glb_dedup::has_anchor_overlap(&history, &records.messages)
        };
        for _ in 0..max_scroll_pages {
            if self.phase() != CollectorPhase::Syncing {
                bail!("備份已中止");
            }
            if has_verified_anchor(&records) || !page.scroll_room_up().await? {
                break;
            }
            sleep(Duration::from_millis(950)).await;
            let (next, next_avatars) = to_records(
                page.extract_room_with_opts(&remote.title, ctx.media_opts)
                    .await?,
            );
            if next.messages.len() <= records.messages.len() {
                break;
            }
            records = next;
            if !next_avatars.is_empty() {
                avatars = next_avatars;
            }
        }
        let gap = if !records.messages.is_empty() && !has_verified_anchor(&records) {
            let before_timestamp = records
                .messages
                .first()
                .map(|m| m.timestamp)
                .unwrap_or_else(|| Local::now().fixed_offset());
            let unverified_overlap = before_timestamp <= newest_stored;
            warn!(
                "Capture of {} did not match stored content anchor (unverified_overlap={unverified_overlap}); recording HistoryGap",
                records.chat.chat_id
            );
            Some(HistoryGap {
                chat_id: records.chat.chat_id.clone(),
                chat_title: records.chat.title.clone(),
                detected_at: Local::now().fixed_offset(),
                after_timestamp: newest_stored,
                before_timestamp,
                unverified_overlap,
            })
        } else {
            None
        };
        Ok((records, avatars, history, gap))
    }

    async fn save_extracted_avatars(&self, members: &[Sender], avatars: Vec<ExtractedAvatar>) {
        if avatars.is_empty() {
            return;
        }
        let mut decoded = Vec::new();
        for av in avatars {
            let Some((_, bytes)) = decode_data_url(&av.data_url) else {
                continue;
            };
            let sender_id = av
                .sender_mid
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    let name = av.sender_name.as_deref()?.trim();
                    if name.is_empty() {
                        return None;
                    }
                    members
                        .iter()
                        .find(|m| m.display_name.trim() == name)
                        .map(|m| m.id.clone())
                        .or_else(|| Some(derive_txt_sender_id(name)))
                });
            if let Some(id) = sender_id {
                decoded.push((id, bytes));
            }
        }
        if decoded.is_empty() {
            return;
        }
        let _ = self
            .with_store(move |store| {
                for (id, bytes) in decoded {
                    let _ = store.save_avatar(&id, &bytes);
                }
                Ok(())
            })
            .await;
    }

    /// Attach full-resolution original images/videos (via LINE's Letter-Sealing `Az.save`),
    /// falling back to captured DOM preview thumbnails when media has expired on LINE's server.
    async fn attach_captured_media(
        &self,
        page: &LinePage,
        chat_id: &str,
        captured: &[MessageRecord],
        media: Vec<(usize, String)>,
        outcome: &IngestOutcome,
        opts: RoomMediaOpts,
    ) -> Result<usize> {
        let new_messages: HashMap<usize, &MessageRecord> =
            outcome.appended.iter().map(|(i, m)| (*i, m)).collect();
        let recent = self
            .store
            .query_messages(chat_id, MessageWindow::Latest, 35)?;
        let mut taken = HashSet::new();
        let mut uploads = Vec::new();
        let mut attempted_server_ids = HashSet::new();

        for (idx, data_url) in media {
            let target = new_messages
                .get(&idx)
                .copied()
                .or_else(|| find_stored_counterpart(&recent, &captured[idx], &taken));
            let Some(target) = target else {
                continue;
            };
            if !wants_category(target.msg_type, opts) {
                continue;
            }

            // Try full-resolution original download when the original category is enabled:
            let wants_original = wants_original_download(target.msg_type, opts);
            if wants_original
                && let Some(server_id) = target.id.strip_prefix("line_")
                && attempted_server_ids.insert(server_id.to_string())
            {
                match page
                    .download_original_media(&self.paths.downloads, server_id)
                    .await
                {
                    Ok(Some((orig_name, orig_bytes))) if !orig_bytes.is_empty() => {
                        let sniffed = sniff_mime_from_bytes(&orig_bytes).map(str::to_string);
                        taken.insert(target.seq);
                        uploads.push(MediaUpload {
                            target_id: Some(target.id.clone()),
                            target_seq: Some(target.seq),
                            filename: orig_name,
                            mime: sniffed,
                            bytes: orig_bytes,
                        });
                        continue;
                    }
                    Ok(_) => {}
                    Err(err) => {
                        warn!(
                            "Original media download for {} failed, falling back to thumbnail: {err:#}",
                            target.id
                        );
                    }
                }
            }

            if let Some((mime, bytes)) = decode_data_url(&data_url) {
                taken.insert(target.seq);
                uploads.push(MediaUpload {
                    target_id: Some(target.id.clone()),
                    target_seq: Some(target.seq),
                    filename: media_filename(target, &mime),
                    mime: Some(mime),
                    bytes,
                });
            }
        }

        // Also attempt original downloads for any newly appended or recent Image/Video messages
        // that did not yield a DOM thumbnail `data_url` (e.g. `download_thumbnails=false` or unrendered poster):
        for target in outcome.appended.iter().map(|(_, m)| m).chain(recent.iter()) {
            if taken.contains(&target.seq)
                || target.media.is_some()
                || !wants_original_download(target.msg_type, opts)
            {
                continue;
            }
            let Some(server_id) = target.id.strip_prefix("line_") else {
                continue;
            };
            if !attempted_server_ids.insert(server_id.to_string()) {
                continue;
            }
            if let Ok(Some((orig_name, orig_bytes))) = page
                .download_original_media(&self.paths.downloads, server_id)
                .await
                && !orig_bytes.is_empty()
            {
                let sniffed = sniff_mime_from_bytes(&orig_bytes).map(str::to_string);
                taken.insert(target.seq);
                uploads.push(MediaUpload {
                    target_id: Some(target.id.clone()),
                    target_seq: Some(target.seq),
                    filename: orig_name,
                    mime: sniffed,
                    bytes: orig_bytes,
                });
            }
        }

        if uploads.is_empty() {
            return Ok(0);
        }
        let chat_id = chat_id.to_string();
        let results = self
            .with_store(move |store| store.attach_media_files(&chat_id, uploads))
            .await?;
        Ok(results.iter().filter(|r| r.is_ok()).count())
    }

    /// Download file attachments (.pdf, .zip, ...) of new and recent messages.
    async fn download_files(
        &self,
        page: &LinePage,
        chat_id: &str,
        appended: usize,
    ) -> Result<usize> {
        let window = appended.max(MEDIA_BACKFILL_WINDOW);
        let messages = self
            .store
            .query_messages(chat_id, MessageWindow::Latest, window)?;
        let mut saved = 0;
        for msg in messages {
            if msg.msg_type != MessageType::File || msg.media.is_some() {
                continue;
            }
            let name = strip_file_size_suffix(msg.text.as_deref().unwrap_or(""));
            if name.is_empty() {
                continue;
            }
            match page.download_file(&self.paths.downloads, name).await {
                Ok(Some((filename, bytes))) => {
                    let chat_id = chat_id.to_string();
                    let upload = MediaUpload {
                        target_id: Some(msg.id.clone()),
                        target_seq: Some(msg.seq),
                        filename,
                        mime: None,
                        bytes,
                    };
                    self.with_store(move |store| store.attach_media_file(&chat_id, upload))
                        .await?;
                    saved += 1;
                }
                Ok(None) => info!("File attachment #{} is not available", msg.seq),
                Err(err) => warn!("File attachment #{} failed: {err:#}", msg.seq),
            }
        }
        Ok(saved)
    }

    /// Run a blocking store operation without stalling the async runtime.
    async fn with_store<T: Send + 'static>(
        &self,
        f: impl FnOnce(&BackupStore) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let store = Arc::clone(&self.store);
        tokio::task::spawn_blocking(move || f(&store))
            .await
            .context("Store task failed")?
    }
}

impl SyncContext {
    fn chat_id_for(&self, title: &str) -> Option<String> {
        self.stored_chats
            .iter()
            .find(|c| c.title.trim() == title.trim())
            .map(|c| c.chat_id.clone())
    }
}

fn chat_id_of(identity: &ChatIdentity) -> &str {
    match identity {
        ChatIdentity::Known(id) => id,
        _ => "",
    }
}

/// Chat ID for a room whose title-derived ID belongs to another room of the same name.
fn derive_room_chat_id(room_mid: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(room_mid.trim().as_bytes());
    let hex: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    format!("chat_room_{hex}")
}

async fn pause_between(min_ms: u64, max_ms: u64) {
    let spread = u64::from(Utc::now().timestamp_subsec_millis()) % (max_ms - min_ms);
    sleep(Duration::from_millis(min_ms + spread)).await;
}

fn wants_original_download(msg_type: MessageType, opts: RoomMediaOpts) -> bool {
    match msg_type {
        MessageType::Image | MessageType::Gif => opts.download_images,
        MessageType::Video => opts.download_videos,
        _ => false,
    }
}

fn wants_category(msg_type: MessageType, opts: RoomMediaOpts) -> bool {
    match msg_type {
        MessageType::Image | MessageType::Gif => opts.download_images || opts.download_thumbnails,
        MessageType::Video => opts.download_videos || opts.download_thumbnails,
        MessageType::Audio | MessageType::File => opts.download_files,
        MessageType::Sticker => opts.save_stickers && opts.download_stickers,
        _ => false,
    }
}

fn lacks_media_for_opts(msg: &MessageRecord, opts: RoomMediaOpts) -> bool {
    msg.media.is_none() && wants_category(msg.msg_type, opts)
}

fn lacks_media(msg: &MessageRecord) -> bool {
    msg.media.is_none()
        && matches!(
            msg.msg_type,
            MessageType::Image
                | MessageType::Sticker
                | MessageType::Video
                | MessageType::Audio
                | MessageType::File
        )
}

/// Find the stored message a captured one corresponds to, if its media is still missing.
fn find_stored_counterpart<'a>(
    stored: &'a [MessageRecord],
    captured: &MessageRecord,
    taken: &HashSet<u64>,
) -> Option<&'a MessageRecord> {
    let minute = |m: &MessageRecord| m.timestamp.timestamp().div_euclid(60);
    stored.iter().find(|m| {
        lacks_media(m)
            && !taken.contains(&m.seq)
            && m.msg_type == captured.msg_type
            && m.sender.display_name.trim() == captured.sender.display_name.trim()
            && minute(m) == minute(captured)
    })
}

fn media_filename(msg: &MessageRecord, mime: &str) -> String {
    let prefix = match msg.msg_type {
        MessageType::Sticker => "line_sticker",
        MessageType::Video => "line_video",
        MessageType::Audio => "line_audio",
        MessageType::Gif => "line_gif",
        _ => "line_img",
    };
    let ext = ext_for_mime(mime).unwrap_or(match msg.msg_type {
        MessageType::Video | MessageType::Audio => "bin",
        _ => "png",
    });
    format!("{prefix}.{ext}")
}

fn decode_data_url(data_url: &str) -> Option<(String, Vec<u8>)> {
    let (meta, b64) = data_url.strip_prefix("data:")?.split_once(";base64,")?;
    let bytes = BASE64.decode(b64.trim()).ok()?;
    let mime =
        sniff_mime_from_bytes(&bytes).unwrap_or(if meta.is_empty() { "image/png" } else { meta });
    (!bytes.is_empty()).then(|| (mime.to_string(), bytes))
}
