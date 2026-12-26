import { MouseEvent } from 'react';
import { api, hasInjectedDesktopToken } from '../api';

const URL_PATTERN = /(https?:\/\/[^\s<>"')\]，。、；！？「」『』【】（）]+)/g;

export function handleExternalLinkClick(e: MouseEvent<HTMLAnchorElement>, url: string) {
  if (hasInjectedDesktopToken()) {
    e.preventDefault();
    void api.openExternalUrl(url);
  }
}

export function LinkifiedText({ text }: { text: string }) {
  return text.split(URL_PATTERN).map((part, i) =>
    // Splitting by a pattern with one group puts the matches at odd positions.
    i % 2 === 1 ? (
      <a
        key={i}
        href={part}
        target="_blank"
        rel="noopener noreferrer"
        className="msg-link"
        onClick={(e) => handleExternalLinkClick(e, part)}
      >
        {part}
      </a>
    ) : (
      part
    )
  );
}

export function HighlightedText({ text, query }: { text: string; query: string }) {
  const q = query.trim();
  const idx = q ? text.toLowerCase().indexOf(q.toLowerCase()) : -1;
  if (idx === -1) return text;
  return (
    <>
      {text.slice(0, idx)}
      <mark className="hl">{text.slice(idx, idx + q.length)}</mark>
      {text.slice(idx + q.length)}
    </>
  );
}
