async (S) => {
    if (!document.querySelector(S.gnb_root)) return 'not_logged_in';
    // The "more" menu is the last button of the navigation bar; its label is not translated.
    let more = document.querySelector('button[aria-label="Popover more actions"]');
    if (!more) {
        const buttons = document.querySelector(S.gnb_root).querySelectorAll('button');
        more = buttons[buttons.length - 1];
    }
    if (!more) return 'no_menu_button';
    more.click();
    // The menu has two groups: settings / help / about, then log out / quit. The entries are
    // translated, so "log out" is found by its position: the first of the two in the last group.
    for (let attempt = 0; attempt < 15; attempt++) {
        const groups = document.querySelectorAll('#modal-root ul');
        if (groups.length >= 2) {
            const entries = groups[groups.length - 1].querySelectorAll('button');
            if (entries.length === 2) {
                entries[0].click();
                return 'clicked';
            }
        }
        await new Promise((r) => setTimeout(r, 200));
    }
    return 'no_menu';
}
