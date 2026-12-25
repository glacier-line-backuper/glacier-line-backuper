(S) => {
    const navs = document.querySelectorAll(S.gnb_nav_buttons);
    if (navs.length >= 2) {
        navs[1].click();
        return true;
    }
    return false;
}
