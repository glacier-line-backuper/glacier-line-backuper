async (S, fallbackTitle, mediaBudget, rawOpts) => {
    const opts = Object.assign(
        {
            saveStickers: true,
            downloadThumbnails: true,
            downloadImages: true,
            downloadVideos: true,
            downloadStickers: true,
        },
        rawOpts || {}
    );
    const room = document.querySelector(S.chatroom_root) || document.body;
    const headerEl = document.querySelector(S.chatroom_header_title);
    const title = (headerEl && headerEl.innerText.trim()) || fallbackTitle;

    async function fetchBlobWithTimeout(url, maxBytes, timeoutMs = 6000) {
        const ctrl = new AbortController();
        const timer = setTimeout(() => ctrl.abort(), timeoutMs);
        try {
            const resp = await fetch(url, { signal: ctrl.signal });
            if (!resp.ok) return null;
            const blob = await resp.blob();
            if (!blob || blob.size === 0 || blob.size > maxBytes) return null;
            return await new Promise((resolve) => {
                const reader = new FileReader();
                reader.onloadend = () =>
                    resolve(typeof reader.result === 'string' ? reader.result : null);
                reader.onerror = () => resolve(null);
                reader.readAsDataURL(blob);
            });
        } finally {
            clearTimeout(timer);
        }
    }

    async function imgToDataUrl(img, maxDim = 0) {
        if (!img || !img.src) return null;
        if (img.src.startsWith('data:image/') && maxDim === 0) return img.src;
        if (maxDim > 0 && img.naturalWidth > 0 && img.naturalHeight > 0) {
            try {
                const scale = Math.min(1, maxDim / Math.max(img.naturalWidth, img.naturalHeight));
                const w = Math.max(1, Math.round(img.naturalWidth * scale));
                const h = Math.max(1, Math.round(img.naturalHeight * scale));
                const c = document.createElement('canvas');
                c.width = w;
                c.height = h;
                c.getContext('2d').drawImage(img, 0, 0, w, h);
                return c.toDataURL('image/jpeg', 0.85);
            } catch (_) {}
        }
        try {
            const fetched = await fetchBlobWithTimeout(img.src, 15 * 1024 * 1024);
            if (fetched) return fetched;
        } catch (_) {}
        try {
            if (img.naturalWidth > 0 && img.naturalHeight > 0) {
                const c = document.createElement('canvas');
                c.width = img.naturalWidth;
                c.height = img.naturalHeight;
                c.getContext('2d').drawImage(img, 0, 0);
                return c.toDataURL('image/png');
            }
        } catch (_) {}
        return null;
    }

    const combinedSelector = `${S.date_divider}, ${S.system_message}, ${S.message_row}`;
    const rawNodes = Array.from(room.querySelectorAll(combinedSelector));

    // Keep outermost matched message_row so nested sub-elements are not double-counted.
    const filtered = rawNodes.filter((el) => {
        for (let p = el.parentElement; p && p !== room; p = p.parentElement) {
            if (p.matches && p.matches(S.message_row)) return false;
        }
        return true;
    });

    // Walk ALL ancestors of the first item up to `room` to detect CSS Module `column-reverse`
    // containers (`messageList-module__*`), sorting strictly oldest (top) -> newest (bottom).
    let isColReverse = false;
    if (filtered.length > 0) {
        for (let p = filtered[0].parentElement; p && p !== document.body; p = p.parentElement) {
            if (getComputedStyle(p).flexDirection === 'column-reverse') {
                isColReverse = true;
                break;
            }
            if (p === room) break;
        }
    }
    const nodes = filtered
        .map((el, domIdx) => {
            const rect = el.getBoundingClientRect();
            return {
                el,
                domIdx,
                top: rect.top,
                hasLayout: rect.height > 0 || rect.width > 0,
            };
        })
        .sort((a, b) => {
            if (a.hasLayout && b.hasLayout && Math.abs(a.top - b.top) > 0.5) {
                return a.top - b.top;
            }
            return isColReverse ? b.domIdx - a.domIdx : a.domIdx - b.domIdx;
        })
        .map((x) => x.el);

    let detectedRoomMid = null;

    function extractFiberMeta(el, isSelf) {
        try {
            let node = el;
            for (let d = 0; d < 4 && node; d++, node = node.parentElement) {
                const fk = Object.keys(node).find(
                    (k) => k.startsWith('__reactFiber$') || k.startsWith('__reactInternalInstance$')
                );
                if (!fk) continue;
                let fiber = node[fk];
                for (let hop = 0; hop < 16 && fiber; hop++, fiber = fiber.return) {
                    const p = fiber.memoizedProps;
                    if (!p || typeof p !== 'object') continue;
                    const cand = p.message || p.msg || p.chatMessage || p.item || p;
                    if (cand && typeof cand === 'object') {
                        const rawId = cand.id || cand.messageId || cand.serverId;
                        const rawTs = cand.createdTime || cand.deliveredTime || cand.timestamp;
                        const rawFrom = cand.from || cand.fromMid || cand.senderMid;
                        const rawTo = cand.to || cand.toMid || cand.chatId || cand.roomMid;
                        const relatedId = cand.relatedMessageId;
                        const meta = cand.contentMetadata || cand.metadata;
                        if (!detectedRoomMid) {
                            const rmid =
                                cand.chatId ||
                                cand.roomMid ||
                                (rawTo && /^[cur][0-9a-f]{16,}/i.test(String(rawTo)) && (String(rawTo)[0] !== 'u' || isSelf)
                                    ? String(rawTo)
                                    : !isSelf && rawFrom && /^u[0-9a-f]{16,}/i.test(String(rawFrom))
                                    ? String(rawFrom)
                                    : null);
                            if (rmid && /^[cur][0-9a-f]{16,}/i.test(String(rmid))) {
                                detectedRoomMid = String(rmid);
                            }
                        }
                        if (
                            rawId &&
                            (typeof rawId === 'string' || typeof rawId === 'number') &&
                            String(rawId).length >= 5
                        ) {
                            const tsNum = Number(rawTs);
                            const altText =
                                (meta && (meta.ALT_TEXT || meta.altText)) ||
                                (typeof cand.text === 'string' && cand.text.trim()
                                    ? cand.text.trim()
                                    : null);
                            return {
                                server_id: String(rawId),
                                created_time_ms:
                                    Number.isFinite(tsNum) && tsNum > 1000000000000
                                        ? Math.trunc(tsNum)
                                        : null,
                                sender_mid: rawFrom ? String(rawFrom) : null,
                                related_message_id:
                                    relatedId && String(relatedId).length >= 5
                                        ? String(relatedId)
                                        : null,
                                sticker_id: meta && meta.STKID ? String(meta.STKID) : null,
                                alt_text: altText ? String(altText) : null,
                            };
                        }
                    }
                }
            }
        } catch (_) {}
        return null;
    }

    function extractReplyQuote(el) {
        try {
            const replyWrap = el.querySelector(
                '[class*="replyMessage-module__"], [class*="replyMessageContent-module__"], [class*="reply_message"]'
            );
            if (!replyWrap) return null;
            const mainTextEl = el.querySelector(S.text_body);
            const quoteAuthorEl = replyWrap.querySelector(
                '[class*="name"], [class*="sender"], [class*="author"], [class*="username"]'
            );
            const quoteTextEl =
                replyWrap.querySelector(
                    '[class*="description"], [class*="quote"], [class*="org_message"]'
                ) || el.querySelector(S.reply_text);
            const qAuthor = quoteAuthorEl ? quoteAuthorEl.innerText.trim() : '';
            const qText = quoteTextEl ? quoteTextEl.innerText.trim() : '';
            if (mainTextEl && quoteTextEl && mainTextEl !== quoteTextEl && qText) {
                return qAuthor ? `${qAuthor}: ${qText}` : qText;
            }
            if (qAuthor && qText && (!mainTextEl || mainTextEl.innerText.trim() !== qText)) {
                return `${qAuthor}: ${qText}`;
            }
        } catch (_) {}
        return null;
    }

    const items = [];
    const avatars = [];
    const seenAvatarKeys = new Set();
    let imgBudget = mediaBudget;
    const imgStartIdx = Math.max(0, nodes.length - 40);

    for (let i = 0; i < nodes.length; i++) {
        const el = nodes[i];
        if (el.matches(S.date_divider)) {
            items.push({ item_kind: 'date', date_text: el.innerText.trim() });
            continue;
        }
        if (el.matches(S.system_message)) {
            const sysText = el.innerText.trim();
            if (
                sysText &&
                !/^unread messages below$/i.test(sysText) &&
                sysText !== '以下為未讀訊息' &&
                sysText !== '未讀訊息如下' &&
                sysText !== 'ここから未読メッセージ'
            ) {
                items.push({ item_kind: 'system', text: sysText });
            }
            continue;
        }

        const isSelf = el.getAttribute('data-direction') === 'reverse';
        const senderEl = el.querySelector(S.sender_name);
        const timeEl = el.querySelector(S.send_time);
        const sender = senderEl ? senderEl.innerText.trim() : null;
        const timeText = timeEl ? timeEl.innerText.trim() : null;
        const fmeta = extractFiberMeta(el, isSelf);
        const replyQuote = extractReplyQuote(el);

        // Capture sender avatar once per unique sender inside this room:
        if (!isSelf) {
            const avatarKey = (fmeta && fmeta.sender_mid) || sender;
            if (avatarKey && !seenAvatarKeys.has(avatarKey) && avatars.length < 25) {
                const avatarImg = el.querySelector('[class*="profileImage-module__"] img');
                if (avatarImg && avatarImg.src) {
                    seenAvatarKeys.add(avatarKey);
                    const avatarUrl = await imgToDataUrl(avatarImg, 96);
                    if (avatarUrl) {
                        avatars.push({
                            sender_mid: fmeta ? fmeta.sender_mid : null,
                            sender_name: sender,
                            data_url: avatarUrl,
                        });
                    }
                }
            }
        }

        const baseMeta = {
            sender_mid: fmeta ? fmeta.sender_mid : null,
            server_id: fmeta ? fmeta.server_id : null,
            created_time_ms: fmeta ? fmeta.created_time_ms : null,
            related_message_id: fmeta ? fmeta.related_message_id : null,
            reply_quote: replyQuote,
        };

        const inReplyQuote = (node) =>
            Boolean(
                node.closest &&
                    node.closest(
                        '[class*="replyTargetMessage-module__"], [class*="replyMessage-module__"]'
                    )
            );
        const imgs = Array.from(el.querySelectorAll(S.image_el)).filter((n) => !inReplyQuote(n));
        if (imgs.length > 0) {
            for (let k = 0; k < imgs.length; k++) {
                const img = imgs[k];
                const itemWrap = img.closest && img.closest('[data-message-id]');
                const itemServerId =
                    (itemWrap && itemWrap.getAttribute('data-message-id')) ||
                    (baseMeta.server_id && imgs.length > 1
                        ? `${baseMeta.server_id}_${k}`
                        : baseMeta.server_id);
                let dataUrl = null;
                if (opts.downloadThumbnails && i >= imgStartIdx && imgBudget > 0) {
                    dataUrl = await imgToDataUrl(img);
                    if (dataUrl) imgBudget--;
                }
                items.push({
                    item_kind: 'message',
                    is_self: isSelf,
                    sender,
                    ...baseMeta,
                    server_id: itemServerId,
                    time_text: timeText,
                    msg_type: 'image',
                    text: '圖片',
                    image_data_url: dataUrl,
                });
            }
            continue;
        }

        const stickerImg = Array.from(el.querySelectorAll(S.sticker_el)).find(
            (n) => !inReplyQuote(n)
        );
        if (stickerImg) {
            if (!opts.saveStickers) {
                continue;
            }
            let dataUrl = null;
            if (opts.downloadStickers && i >= imgStartIdx && imgBudget > 0) {
                dataUrl = await imgToDataUrl(stickerImg);
                if (!dataUrl && fmeta && fmeta.sticker_id) {
                    try {
                        dataUrl = await fetchBlobWithTimeout(
                            `https://stickershop.line-scdn.net/stickershop/v1/sticker/${fmeta.sticker_id}/iPhone/sticker@2x.png`,
                            5 * 1024 * 1024
                        );
                    } catch (_) {}
                }
                if (dataUrl) imgBudget--;
            }
            items.push({
                item_kind: 'message',
                is_self: isSelf,
                sender,
                ...baseMeta,
                time_text: timeText,
                msg_type: 'sticker',
                text: '貼圖',
                image_data_url: dataUrl,
            });
            continue;
        }

        const fileEl = el.querySelector(S.file_name);
        if (fileEl) {
            const sizeEl = el.querySelector('[class*="fileMessageContent-module__size__"]');
            const fname = fileEl.innerText.trim() || '檔案';
            const fsize = sizeEl ? sizeEl.innerText.trim() : '';
            items.push({
                item_kind: 'message',
                is_self: isSelf,
                sender,
                ...baseMeta,
                time_text: timeText,
                msg_type: 'file',
                text: fsize ? `${fname} (${fsize})` : fname,
            });
            continue;
        }

        const videoWrap = el.querySelector(S.video_wrap);
        if (videoWrap) {
            let dataUrl = null;
            if ((opts.downloadVideos || opts.downloadThumbnails) && i >= imgStartIdx && imgBudget > 0) {
                const vidEl = videoWrap.querySelector('video');
                const thumbImg = videoWrap.querySelector('img');
                if (opts.downloadVideos && vidEl && vidEl.src && vidEl.src.startsWith('blob:')) {
                    try {
                        dataUrl = await fetchBlobWithTimeout(vidEl.src, 25 * 1024 * 1024);
                    } catch (_) {}
                }
                if (!dataUrl && opts.downloadThumbnails && thumbImg) {
                    dataUrl = await imgToDataUrl(thumbImg);
                }
                if (dataUrl) imgBudget--;
            }
            items.push({
                item_kind: 'message',
                is_self: isSelf,
                sender,
                ...baseMeta,
                time_text: timeText,
                msg_type: 'video',
                text: '影片',
                image_data_url: dataUrl,
            });
            continue;
        }

        const audioWrap = el.querySelector(S.audio_wrap);
        if (audioWrap) {
            let dataUrl = null;
            if (opts.downloadFiles !== false && i >= imgStartIdx && imgBudget > 0) {
                const audEl = audioWrap.querySelector('audio');
                if (audEl && audEl.src && audEl.src.startsWith('blob:')) {
                    try {
                        dataUrl = await fetchBlobWithTimeout(audEl.src, 15 * 1024 * 1024);
                    } catch (_) {}
                }
                if (dataUrl) imgBudget--;
            }
            items.push({
                item_kind: 'message',
                is_self: isSelf,
                sender,
                ...baseMeta,
                time_text: timeText,
                msg_type: 'audio',
                text: '語音訊息',
                image_data_url: dataUrl,
            });
            continue;
        }

        const textEl = el.querySelector(S.text_body) || el.querySelector(S.reply_text);
        const body = textEl ? textEl.innerText : '';
        if (body.trim().length > 0) {
            items.push({
                item_kind: 'message',
                is_self: isSelf,
                sender,
                ...baseMeta,
                time_text: timeText,
                msg_type: 'text',
                text: body,
            });
            continue;
        }

        const contactEl = el.querySelector('[class*="contactMessageContent-module__name__"]');
        if (contactEl && contactEl.innerText.trim()) {
            items.push({
                item_kind: 'message',
                is_self: isSelf,
                sender,
                ...baseMeta,
                time_text: timeText,
                msg_type: 'text',
                text: `[聯絡資訊] ${contactEl.innerText.trim()}`,
            });
            continue;
        }

        const flexEl = el.querySelector('[class*="FlexMessage-module__flex-renderer__"]');
        const iframeWrap = el.querySelector('[class*="iframeMessageContent-module__"]');
        if (flexEl || iframeWrap || (fmeta && fmeta.alt_text)) {
            let richText = '';
            if (flexEl) {
                const cloned = flexEl.cloneNode(true);
                for (const meta of cloned.querySelectorAll('[class*="metaInfo-module__"]')) {
                    meta.remove();
                }
                richText = (cloned.innerText || cloned.textContent || '').trim();
                if (timeText && richText === timeText) richText = '';
            }
            if (!richText && (iframeWrap || flexEl)) {
                const scope = iframeWrap || flexEl;
                const ifr = scope.querySelector('iframe');
                if (ifr) {
                    try {
                        if (ifr.contentDocument && ifr.contentDocument.body) {
                            richText = ifr.contentDocument.body.innerText.trim();
                        }
                    } catch (_) {}
                    if (!richText && ifr.getAttribute('title')) {
                        richText = ifr.getAttribute('title').trim();
                    }
                }
            }
            if (!richText && fmeta && fmeta.alt_text) {
                richText = fmeta.alt_text.trim();
            }
            items.push({
                item_kind: 'message',
                is_self: isSelf,
                sender,
                ...baseMeta,
                time_text: timeText,
                msg_type: 'text',
                text: richText || '[卡片訊息]',
            });
        }
    }

    return { title, room_mid: detectedRoomMid, items, avatars };
}
