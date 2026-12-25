(S) => {
    const header = document.querySelector(S.chatroom_header_title);
    return header ? header.innerText.trim() : null;
}
