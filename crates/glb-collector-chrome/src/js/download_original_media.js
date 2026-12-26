(S, serverId) => {
    const room = document.querySelector(S.chatroom_root) || document.body;

    function findFiberActionSave(startNode) {
        let node = startNode;
        for (let d = 0; d < 6 && node && node !== room; d++, node = node.parentElement) {
            const fk = Object.keys(node).find(
                (k) => k.startsWith('__reactFiber$') || k.startsWith('__reactInternalInstance$')
            );
            if (!fk) continue;
            let fiber = node[fk];
            for (let hop = 0; hop < 22 && fiber; hop++, fiber = fiber.return) {
                const p = fiber.memoizedProps;
                if (!p || typeof p !== 'object') continue;
                const ag = p.actionGroupProps;
                if (ag && Array.isArray(ag.actions) && ag.actions.length > 0) {
                    const saveAction = ag.actions[0];
                    if (saveAction && typeof saveAction.onClick === 'function') {
                        return saveAction.onClick;
                    }
                }
            }
        }
        return null;
    }

    function rowHasServerId(el, targetId) {
        let node = el;
        for (let d = 0; d < 4 && node; d++, node = node.parentElement) {
            const fk = Object.keys(node).find(
                (k) => k.startsWith('__reactFiber$') || k.startsWith('__reactInternalInstance$')
            );
            if (!fk) continue;
            let fiber = node[fk];
            for (let hop = 0; hop < 14 && fiber; hop++, fiber = fiber.return) {
                const p = fiber.memoizedProps;
                if (!p || typeof p !== 'object') continue;
                const cand = p.message || p.msg || p.chatMessage || p.item || p;
                if (cand && typeof cand === 'object') {
                    const rawId = cand.id || cand.messageId || cand.serverId;
                    if (rawId && String(rawId) === targetId) return true;
                }
                if (Array.isArray(p.messageList)) {
                    if (p.messageList.some((m) => m && String(m.id) === targetId)) return true;
                }
            }
        }
        return false;
    }

    // 1. Direct match via `data-message-id` attribute on image group items:
    const directItem = Array.from(room.querySelectorAll('[data-message-id]')).find(
        (el) => el.getAttribute('data-message-id') === String(serverId)
    );
    if (directItem) {
        // For multi-image groups, check if there is a checkbox to isolate just this single image;
        // if single image (no checkbox mode), invoke actionGroupProps.actions[0].onClick directly.
        const saveFn = findFiberActionSave(directItem);
        if (saveFn) {
            try {
                saveFn();
                return true;
            } catch (_) {}
        }
    }

    // 2. Match message row via React Fiber `message.id`:
    const rows = Array.from(room.querySelectorAll(S.message_row));
    for (let i = rows.length - 1; i >= 0; i--) {
        if (rowHasServerId(rows[i], String(serverId))) {
            const target =
                rows[i].querySelector('[class*="videoMessageContent-module__"]') ||
                rows[i].querySelector('[class*="imageMessageContent-module__"]') ||
                rows[i];
            const saveFn = findFiberActionSave(target);
            if (saveFn) {
                try {
                    saveFn();
                    return true;
                } catch (_) {}
            }
        }
    }
    return false;
}
