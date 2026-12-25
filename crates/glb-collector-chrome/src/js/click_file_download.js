(S, target) => {
    const rows = Array.from(document.querySelectorAll(S.message_row));
    for (let i = rows.length - 1; i >= 0; i--) {
        const nameEl = rows[i].querySelector(S.file_name);
        if (nameEl && nameEl.innerText.trim() === target) {
            const btn = rows[i].querySelector('[class*="fileMessageContent-module__button_download__"]') || nameEl;
            btn.click();
            return true;
        }
    }
    return false;
}
