(S) => {
    if (document.querySelector(S.gnb_root)) {
        return { kind: "logged_in" };
    }
    const pinEl = document.querySelector(S.pin_code);
    if (pinEl && pinEl.innerText && pinEl.innerText.trim().length > 0) {
        return { kind: "pin", pin_code: pinEl.innerText.trim() };
    }
    if (document.querySelector(S.login_page)) {
        let refreshed = false;
        const refreshBtn = document.querySelector(S.qr_refresh_button);
        if (refreshBtn && refreshBtn.offsetParent !== null) {
            refreshBtn.click();
            refreshed = true;
        }
        const canvas = document.querySelector(S.qr_canvas);
        let qr = null;
        if (canvas && typeof canvas.toDataURL === 'function' && canvas.width > 20) {
            try { qr = canvas.toDataURL('image/png'); } catch (_) {}
        }
        return { kind: "qr", qr_data_url: qr, refreshed_qr: refreshed };
    }
    return { kind: "loading" };
}
