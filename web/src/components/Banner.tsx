interface BannerProps {
  kind: 'info' | 'error';
  message: string | null;
  onClose: () => void;
}

export function Banner({ kind, message, onClose }: BannerProps) {
  if (!message) return null;
  return (
    <div className={`banner banner-${kind}`} role={kind === 'error' ? 'alert' : 'status'}>
      <span>{message}</span>
      <button type="button" onClick={onClose} aria-label="Close">
        ✕
      </button>
    </div>
  );
}
