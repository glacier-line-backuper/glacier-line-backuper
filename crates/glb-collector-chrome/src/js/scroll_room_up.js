(S) => {
    const room = document.querySelector(S.chatroom_root) || document.body;
    const listEl = room.querySelector('.message_list');
    const rows = Array.from(room.querySelectorAll(S.message_row));
    if (rows.length === 0) return false;
    // Find visually topmost message row and scroll it into view
    let topmost = rows[0];
    let minTop = topmost.getBoundingClientRect().top;
    for (const r of rows) {
        const t = r.getBoundingClientRect().top;
        if (t < minTop) {
            minTop = t;
            topmost = r;
        }
    }
    topmost.scrollIntoView({ block: 'start' });
    if (listEl) {
        if (getComputedStyle(listEl).flexDirection === 'column-reverse') {
            listEl.scrollTop -= Math.max(480, listEl.clientHeight * 0.9);
        } else {
            listEl.scrollTop = 0;
        }
    }
    return true;
}
