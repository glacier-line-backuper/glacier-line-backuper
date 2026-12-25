async (S, target) => {
    // Reported so the caller can tell when the room pane has switched to the new chat.
    const header = document.querySelector(S.chatroom_header_title);
    const previous_header = header ? header.innerText.trim() : null;
    const result = (found) => ({ found, previous_header });

    const scroller = document.querySelector(S.chatlist_scroll);

    function tryClickVisible() {
        const items = Array.from(document.querySelectorAll(S.chatlist_item));
        for (const item of items) {
            const titleEl = item.querySelector(S.chatlist_item_title);
            if (titleEl && titleEl.innerText.trim() === target) {
                const btn = item.querySelector(S.chatlist_item_button) || titleEl;
                btn.click();
                return true;
            }
        }
        return false;
    }

    if (tryClickVisible()) return result(true);
    if (!scroller) return result(false);

    scroller.scrollTop = 0;
    await new Promise((r) => setTimeout(r, 120));
    if (tryClickVisible()) return result(true);

    for (let step = 0; step < 200; step++) {
        const prevTop = scroller.scrollTop;
        scroller.scrollTop = prevTop + Math.max(360, scroller.clientHeight * 0.85);
        await new Promise((r) => setTimeout(r, 180));
        if (tryClickVisible()) return result(true);
        if (scroller.scrollTop === prevTop) break;
    }
    return result(false);
}
