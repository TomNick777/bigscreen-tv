import { Film, Search } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { FormEvent } from "react";
import { api } from "../api/tauri";
import type { MediaItem, MediaMetadata, TmdbSearchResult } from "../types";

export const manualScrapeFocus = 6;
const inputIndex = 20;
const searchIndex = 21;
const closeIndex = 22;
const resultIndex = 100000;

interface Props {
  item: MediaItem;
  series: boolean;
  sourceId: string;
  hasKey: boolean;
  focus: (index: number, className: string) => React.HTMLAttributes<HTMLElement>;
  onFocus: (index: number) => void;
  onClose: () => void;
  onMatched: (info: MediaMetadata) => void;
}

export function ManualMediaScrape({ item, series, sourceId, hasKey, focus, onFocus, onClose, onMatched }: Props) {
  const [query, setQuery] = useState(item.poster_title || item.title);
  const [results, setResults] = useState<TmdbSearchResult[] | null>(null);
  const [busy, setBusy] = useState<"search" | number | null>(null);
  const [error, setError] = useState("");
  const mounted = useRef(false);

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  const search = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const name = query.trim();
    if (!name || busy !== null) return;
    event.currentTarget.querySelector("input")?.blur();
    setBusy("search");
    setError("");
    setResults(null);
    try {
      const found = await api.searchManualMedia(name, series);
      setResults(found);
      if (found.length && mounted.current) onFocus(resultIndex);
    } catch (error) {
      setError(String(error));
    } finally {
      setBusy(null);
    }
  };

  const apply = async (result: TmdbSearchResult) => {
    if (busy !== null) return;
    setBusy(result.id);
    setError("");
    try {
      onMatched(await api.applyManualMediaMatch(sourceId, item, series, result.id));
    } catch (error) {
      setError(String(error));
      setBusy(null);
    }
  };

  return <section className="media-manual-scrape" id="media-manual-scrape" aria-labelledby="media-manual-scrape-title">
    <div className="media-manual-heading">
      <h3 id="media-manual-scrape-title">手动刮削</h3>
      <button type="button" {...focus(closeIndex, "media-detail-button")} onClick={onClose}>关闭</button>
    </div>
    {hasKey ? <>
      <form className="media-manual-search" onSubmit={search}>
        <input {...focus(inputIndex, "tv-input")} data-tv-search="" aria-label="影片名称"
          value={query} maxLength={200} disabled={busy !== null}
          onClick={event => event.currentTarget.focus()}
          onChange={event => { setQuery(event.target.value); setResults(null); setError(""); }} />
        <button {...focus(searchIndex, "media-detail-button")} type="submit" disabled={!query.trim() || busy !== null}>
          <Search size={17} aria-hidden="true" /> 搜索 TMDB
        </button>
      </form>
      {busy === "search" && <p role="status">正在搜索…</p>}
      {error && <p role="alert">{error}</p>}
      {results?.length === 0 && <p role="status">没有找到条目。可以试试原片名。</p>}
      {results && results.length > 0 && <ul className="media-manual-results">
        {results.map((result, index) => <li key={result.id}>
          <button type="button" {...focus(resultIndex + index, "media-manual-result")}
            disabled={busy !== null} onClick={() => void apply(result)}>
            <span className="media-manual-poster">
              <Film size={22} aria-hidden="true" />
              {result.poster_url && <img src={result.poster_url} alt="" loading="lazy" referrerPolicy="no-referrer"
                onError={event => { event.currentTarget.hidden = true; }} />}
            </span>
            <span className="media-manual-result-copy">
              <strong>{result.title}</strong>
              <small>{[
                result.original_title !== result.title ? result.original_title : null,
                result.release_date,
                `TMDB ${result.id}`,
              ].filter(Boolean).join(" · ")}</small>
              {result.overview && <span className="media-manual-overview">{result.overview}</span>}
            </span>
            <span>{busy === result.id ? "应用中…" : "应用"}</span>
          </button>
        </li>)}
      </ul>}
    </> : <p>请先在设置中配置 TMDB API Key。</p>}
  </section>;
}
