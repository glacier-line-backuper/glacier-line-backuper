async (S) => {
    function findChatScroller() {
        const firstItem = document.querySelector(S.chatlist_item);
        for (let el = firstItem && firstItem.parentElement; el && el !== document.body; el = el.parentElement) {
            if (el.scrollHeight > el.clientHeight + 4 && /(auto|scroll|overlay)/.test(getComputedStyle(el).overflowY)) {
                return el;
            }
        }
        const candidates = [
            ...document.querySelectorAll('[class*="chatlist-module__chatlist_wrap__"]'),
            ...document.querySelectorAll(S.chatlist_scroll),
        ];
        for (const root of candidates) {
            for (const el of [root, ...root.querySelectorAll('*')]) {
                if (el.scrollHeight > el.clientHeight + 4 && /(auto|scroll|overlay)/.test(getComputedStyle(el).overflowY)) {
                    return el;
                }
            }
        }
        return document.querySelector(S.chatlist_scroll);
    }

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

    const scroller = findChatScroller();
    if (scroller) {
        scroller.scrollTop = 0;
        scroller.dispatchEvent(new Event('scroll', { bubbles: true }));
        await new Promise((r) => setTimeout(r, 150));
    }
    collectVisible();

    if (scroller) {
        let staleSteps = 0;
        for (let step = 0; step < 200; step++) {
            const prevTop = scroller.scrollTop;
            scroller.scrollTop = prevTop + Math.max(320, scroller.clientHeight * 0.8);
            scroller.dispatchEvent(new Event('scroll', { bubbles: true }));
            await new Promise((r) => setTimeout(r, 220));
            const added = collectVisible();
            if (scroller.scrollTop === prevTop && added === 0) {
                staleSteps++;
                if (staleSteps >= 2) break;
            } else {
                staleSteps = 0;
            }
        }
        scroller.scrollTop = 0;
        scroller.dispatchEvent(new Event('scroll', { bubbles: true }));
    }

    return out;
}
