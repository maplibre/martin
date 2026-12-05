import { useEffect, useState } from 'react';
import Icon from './Icon';

export default function CopyButton({
  text,
  label = 'Copy command',
}: {
  text: string;
  label?: string;
}) {
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    if (!copied) return;
    const id = setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(id);
  }, [copied]);

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
    } catch {
      // Clipboard access denied: the command stays selectable.
    }
  };

  return (
    <button
      aria-label={copied ? 'Copied' : label}
      className="icon-button"
      onClick={copy}
      type="button"
    >
      <Icon name={copied ? 'check' : 'copy'} size={16} />
    </button>
  );
}
