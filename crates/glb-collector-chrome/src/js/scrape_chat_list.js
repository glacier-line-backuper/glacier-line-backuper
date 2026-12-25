async (S) => {
    const scroller = document.querySelector(S.chatlist_scroll);
    const out = [];
    const seen = new Set();

    function collectVisible() {
        let added = 0;
        const items = Array.from(document.querySelectorAll(S.chatlist_item));
        for (const item of items) {
            const titleEl = item.querySelector(S.chatlist_item_title);
            const title = titleEl ? titleEl.innerText.trim() : '';
            if (!title || seen.has(title)) continue;
            seen.add(title);
            const prevEl = item.querySelector(S.chatlist_item_preview);
            const dateEl = item.querySelector(S.chatlist_item_date);
            const unreadEl = item.querySelector(S.chatlist_item_unread);
            const unreadRaw = unreadEl ? parseInt(unreadEl.innerText.replace(/[^0-9]/g, ''), 10) : 0;
            out.push({
                title,
                preview: prevEl ? prevEl.innerText.trim() : '',
                date_label: dateEl ? dateEl.innerText.trim() : '',
                unread_count: Number.isFinite(unreadRaw) ? unreadRaw : 0,
            });
            added++;
        }
        return added;
    }

    if (scroller) {
        scroller.scrollTop = 0;
        await new Promise((r) => setTimeout(r, 150));
    }
    collectVisible();

    if (scroller) {
        let staleSteps = 0;
        for (let step = 0; step < 200; step++) {
            const prevTop = scroller.scrollTop;
            scroller.scrollTop = prevTop + Math.max(360, scroller.clientHeight * 0.85);
            await new Promise((r) => setTimeout(r, 220));
            const added = collectVisible();
            if (scroller.scrollTop === prevTop || added === 0) {
                staleSteps++;
                if (staleSteps >= 2) break;
            } else {
                staleSteps = 0;
            }
        }
        scroller.scrollTop = 0;
    }

    return out;
}
