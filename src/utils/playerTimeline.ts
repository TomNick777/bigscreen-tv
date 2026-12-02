import type { MediaChapter, MediaSegment } from "../types";

function chapterKind(title: string | null): MediaSegment["kind"] | undefined {
  const name = title?.trim().toLowerCase().replace(/^\d+\s*[-.:、]\s*/, "").replace(/\s+/g, " ");
  if (name && /^(?:intro(?: start)?|opening(?: credits| titles)?|op|片[头頭]|片[头頭]曲|オープニング)$/.test(name)) return "intro";
  if (name && /^(?:outro|end credits|ending(?: credits)?|credits(?: start)?|ed|片尾(?:曲|字幕)?|エンディング)$/.test(name)) return "outro";
}

export function skipSegments(chapters: MediaChapter[], remote: MediaSegment[], duration: number) {
  const valid = ({ start, end }: MediaSegment) => Number.isFinite(start) && Number.isFinite(end)
    && start >= 0 && end > start && (!duration || (start < duration && end <= duration + 1));
  const segments = remote.filter(valid);
  const ordered = [...chapters].sort((a, b) => a.start - b.start);
  for (const [index, chapter] of ordered.entries()) {
    const kind = chapterKind(chapter.title);
    if (!kind || remote.some(segment => segment.kind === kind && valid(segment))) continue;
    const boundary = ordered[index + 1]?.start ?? (duration || undefined);
    const end = Math.min(chapter.end ?? Infinity, boundary ?? Infinity);
    const range = { kind, start: chapter.start, end };
    if (valid(range)) segments.push(range);
  }
  return segments.sort((a, b) => a.start - b.start);
}
