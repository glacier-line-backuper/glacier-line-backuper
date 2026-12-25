async (S) => {
    const navs = document.querySelectorAll(S.gnb_nav_buttons);
    if (navs.length >= 1) navs[0].click();
    // The first entry of the friends tab is the user's own profile.
    for (let attempt = 0; attempt < 10; attempt++) {
        const el = document.querySelector(S.friend_item_name);
        const name = el && el.innerText ? el.innerText.trim() : '';
        if (name) return name;
        await new Promise((r) => setTimeout(r, 200));
    }
    return null;
}
