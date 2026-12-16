import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, BookmarkItem, MapData, MapPoint, MapTopic } from "./api";
import { ageRatio, formatAge, formatDate, formatNumber, yearOf } from "./format";
import { healthReason, isGone, matchesHealth, STATUS_LABEL, STATUS_TONE } from "./health";

interface MapViewProps {
  data: MapData;
  bookmarks: Map<number, BookmarkItem>;
  /** Bookmarks that match the current search or filter; null when nothing is filtered. */
  highlight: Set<number> | null;
  onOpen: (url: string) => void;
  onSetWorks: (b: BookmarkItem, works: boolean) => void;
  /** Shows a topic's bookmarks in the list. */
  onShowTopic: (id: number) => void;
  /** Where a bookmark is saved: "Chrome: Bookmarks bar › Recipes", one per place. */
  placesOf: (b: BookmarkItem) => string[];
  now: number;
  /** The writing AI is downloaded: summaries are written for opened bookmarks. */
  writerInstalled: boolean;
}

/** Themes beyond this many share the grey of "other" (the app makes at most 8). */
const THEME_COLOURS = 8;
/** A topic's bookmarks show as dots once its bubble is this many pixels across (radius). */
const DOTS_FROM = 36;
/** Bookmarks in no topic show as dots from this zoom (times the whole-map zoom). */
const LOOSE_DOTS_FROM = 3;
/** Theme names show until this zoom (times the whole-map zoom). */
const THEME_LABELS_UNTIL = 2.2;
const DOT_RADIUS = 3;
const HIT_RADIUS = 5;
const PADDING = 28;
const MAX_ZOOM = 60;
/** Bookmarks listed in the side panel; the rest are in the list view. */
const PANEL_LIMIT = 150;
/** How faint the oldest bookmarks get (15 years or more; see `ageRatio`). */
const OLDEST_ALPHA = 0.35;

interface View {
  k: number;
  tx: number;
  ty: number;
}

interface Colours {
  series: string[];
  other: string;
  surface: string;
  text: string;
  muted: string;
}

type Hover = { kind: "topic"; topic: MapTopic } | { kind: "point"; point: MapPoint } | null;

function readColours(el: HTMLElement): Colours {
  const css = getComputedStyle(el);
  const v = (name: string) => css.getPropertyValue(name).trim();
  return {
    series: Array.from({ length: THEME_COLOURS }, (_, i) => v(`--series-${i + 1}`)),
    other: v("--series-other"),
    surface: v("--surface"),
    text: v("--text"),
    muted: v("--muted"),
  };
}

export function MapView({
  data,
  bookmarks,
  highlight,
  onOpen,
  onSetWorks,
  onShowTopic,
  placesOf,
  now,
  writerInstalled,
}: MapViewProps) {
  const wrapRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const view = useRef<View>({ k: 1, tx: 0, ty: 0 });
  const fitK = useRef(1);
  const drag = useRef<{ x: number; y: number; moved: number } | null>(null);
  const frame = useRef(0);
  const [size, setSize] = useState({ w: 0, h: 0 });
  const [colours, setColours] = useState<Colours | null>(null);
  const [hover, setHover] = useState<Hover>(null);
  const [mouse, setMouse] = useState({ x: 0, y: 0 });
  const [selected, setSelected] = useState<number | null>(null);
  // A bookmark clicked on the map: shown at the top of the side panel.
  const [picked, setPicked] = useState<number | null>(null);
  const [hoverTheme, setHoverTheme] = useState<number | null>(null);
  // The time slider: show only bookmarks saved by the end of this year (null: all).
  const [untilYear, setUntilYear] = useState<number | null>(null);

  const topicById = useMemo(() => new Map(data.topics.map((t) => [t.id, t])), [data]);
  const themeById = useMemo(() => new Map(data.themes.map((t) => [t.id, t])), [data]);
  const colourOf = useCallback(
    (themeId: number | null) => {
      if (!colours) return "#888";
      if (themeId === null) return colours.muted;
      return themeId >= 1 && themeId <= THEME_COLOURS ? colours.series[themeId - 1] : colours.other;
    },
    [colours],
  );
  /** How each bookmark looks: broken links hollow, old ones faded. */
  const look = useMemo(() => {
    const by = new Map<number, { broken: boolean; alpha: number; year: number | null }>();
    for (const p of data.points) {
      const b = bookmarks.get(p.id);
      const added = b?.addedAt ?? null;
      by.set(p.id, {
        broken: matchesHealth(b?.health ?? null, "problems"),
        alpha: added === null ? 1 : 1 - (1 - OLDEST_ALPHA) * ageRatio(added, now),
        year: added === null ? null : yearOf(added),
      });
    }
    return by;
  }, [data, bookmarks, now]);
  const years = useMemo(() => {
    let first = Infinity;
    for (const l of look.values()) if (l.year !== null) first = Math.min(first, l.year);
    return Number.isFinite(first) ? { first, last: yearOf(now) } : null;
  }, [look, now]);
  /** Whether a bookmark was saved by the slider's year (bookmarks without a date only show for "all"). */
  const inTime = useCallback(
    (id: number) => {
      if (untilYear === null) return true;
      const year = look.get(id)?.year ?? null;
      return year !== null && year <= untilYear;
    },
    [look, untilYear],
  );
  /** Bookmarks per topic at the slider's year (null: all of them). */
  const countThen = useMemo(() => {
    if (untilYear === null) return null;
    const by = new Map<number | null, number>();
    for (const p of data.points) if (inTime(p.id)) by.set(p.topicId, (by.get(p.topicId) ?? 0) + 1);
    return by;
  }, [data, inTime, untilYear]);
  const brokenIn = useMemo(() => {
    const by = new Map<number | null, number>();
    for (const p of data.points) if (look.get(p.id)?.broken) by.set(p.topicId, (by.get(p.topicId) ?? 0) + 1);
    return by;
  }, [data, look]);

  const pointsByTopic = useMemo(() => {
    const by = new Map<number | null, MapPoint[]>();
    for (const p of data.points) {
      const list = by.get(p.topicId) ?? [];
      list.push(p);
      by.set(p.topicId, list);
    }
    return by;
  }, [data]);
  /** Each theme's name sits at the middle of its topics, weighted by size. */
  const themeSpots = useMemo(() => {
    const sums = new Map<number, { x: number; y: number; n: number }>();
    for (const t of data.topics) {
      const s = sums.get(t.themeId) ?? { x: 0, y: 0, n: 0 };
      s.x += t.x * t.count;
      s.y += t.y * t.count;
      s.n += t.count;
      sums.set(t.themeId, s);
    }
    return [...sums.entries()]
      .map(([id, s]) => ({ id, x: s.x / s.n, y: s.y / s.n, n: s.n, name: themeById.get(id)?.name ?? "" }))
      .sort((a, b) => b.n - a.n);
  }, [data, themeById]);
  const linked = useMemo(() => {
    const by = new Map<number, { id: number; strength: number }[]>();
    for (const l of data.links) {
      by.set(l.a, [...(by.get(l.a) ?? []), { id: l.b, strength: l.strength }]);
      by.set(l.b, [...(by.get(l.b) ?? []), { id: l.a, strength: l.strength }]);
    }
    for (const list of by.values()) list.sort((a, b) => b.strength - a.strength);
    return by;
  }, [data]);
  const highlightedTopics = useMemo(() => {
    if (!highlight) return null;
    const set = new Set<number | null>();
    for (const p of data.points) if (highlight.has(p.id)) set.add(p.topicId);
    return set;
  }, [data, highlight]);

  const fit = useCallback(() => {
    const { w, h } = size;
    if (w === 0 || h === 0) return;
    const k = Math.max(0.01, Math.min((w - 2 * PADDING) / data.size, (h - 2 * PADDING) / data.size));
    fitK.current = k;
    view.current = { k, tx: (w - data.size * k) / 2, ty: (h - data.size * k) / 2 };
  }, [size, data.size]);

  // Colours come from the stylesheet, so they follow light and dark mode.
  useEffect(() => {
    const el = wrapRef.current;
    if (!el) return;
    setColours(readColours(el));
    const media = window.matchMedia("(prefers-color-scheme: dark)");
    const update = () => setColours(readColours(el));
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);

  useEffect(() => {
    const el = wrapRef.current;
    if (!el) return;
    const observer = new ResizeObserver(([entry]) => {
      const { width, height } = entry.contentRect;
      setSize({ w: Math.round(width), h: Math.round(height) });
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  // A new grouping: nothing is selected any more.
  useEffect(() => {
    setSelected(null);
    setPicked(null);
    setHover(null);
  }, [data]);

  // A new grouping, or the first look: show the whole map. When only the space
  // changes (a message above the map, a resized window), a map that was zoomed
  // or moved stays as it is, around the same middle.
  const fitted = useRef<{ data: MapData; w: number; h: number; tx: number; ty: number; k: number } | null>(null);
  useEffect(() => {
    if (size.w === 0 || size.h === 0) return;
    const before = fitted.current;
    const { k, tx, ty } = view.current;
    const moved = before !== null && (k !== before.k || tx !== before.tx || ty !== before.ty);
    fit();
    const whole = view.current;
    if (before?.data === data && moved) {
      view.current = { k, tx: tx + (size.w - before.w) / 2, ty: ty + (size.h - before.h) / 2 };
    }
    fitted.current = { data, w: size.w, h: size.h, ...whole };
  }, [data, size, fit]);

  const draw = useCallback(() => {
    const canvas = canvasRef.current;
    if (!canvas || !colours || size.w === 0) return;
    const dpr = window.devicePixelRatio || 1;
    if (canvas.width !== size.w * dpr || canvas.height !== size.h * dpr) {
      canvas.width = size.w * dpr;
      canvas.height = size.h * dpr;
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    const { k, tx, ty } = view.current;
    const sx = (x: number) => x * k + tx;
    const sy = (y: number) => y * k + ty;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, size.w, size.h);

    const hoverTopic = hover?.kind === "topic" ? hover.topic.id : null;
    const focus = hoverTopic ?? selected;
    const dimmed = (t: MapTopic) =>
      (hoverTheme !== null && t.themeId !== hoverTheme) ||
      (countThen !== null && !countThen.get(t.id)) ||
      (highlightedTopics !== null && !highlightedTopics.has(t.id));

    // Lines between topics with similar content.
    ctx.lineCap = "round";
    for (const l of data.links) {
      const a = topicById.get(l.a);
      const b = topicById.get(l.b);
      if (!a || !b) continue;
      const ax = sx(a.x), ay = sy(a.y), bx = sx(b.x), by = sy(b.y);
      const d = Math.hypot(bx - ax, by - ay);
      const ra = a.r * k, rb = b.r * k;
      if (d <= ra + rb + 2) continue;
      const ux = (bx - ax) / d, uy = (by - ay) / d;
      const touches = focus !== null && (l.a === focus || l.b === focus);
      const faded = dimmed(a) || dimmed(b);
      ctx.globalAlpha = focus !== null ? (touches ? 0.85 : 0.05) : faded ? 0.04 : 0.12 + 0.4 * l.strength;
      ctx.strokeStyle = colours.text;
      ctx.lineWidth = touches ? 2.5 : 1 + 1.5 * l.strength;
      ctx.beginPath();
      ctx.moveTo(ax + ux * ra, ay + uy * ra);
      ctx.lineTo(bx - ux * rb, by - uy * rb);
      ctx.stroke();
    }

    // Topic bubbles.
    for (const t of data.topics) {
      const r = t.r * k;
      const x = sx(t.x), y = sy(t.y);
      if (x + r < 0 || y + r < 0 || x - r > size.w || y - r > size.h) continue;
      const colour = colourOf(t.themeId);
      const faint = dimmed(t);
      ctx.beginPath();
      ctx.arc(x, y, r, 0, Math.PI * 2);
      ctx.globalAlpha = faint ? 0.05 : 0.18;
      ctx.fillStyle = colour;
      ctx.fill();
      ctx.globalAlpha = faint ? 0.25 : 1;
      ctx.lineWidth = t.id === selected ? 3 : t.id === hoverTopic ? 2.5 : 1.5;
      ctx.strokeStyle = t.id === selected ? colours.text : colour;
      ctx.stroke();
    }

    // Bookmarks, once there is room for them (matches always show).
    // Broken links are hollow rings; old bookmarks are fainter.
    const dot = (p: MapPoint, colour: string, radius: number, alpha = 1, fade = true) => {
      const x = sx(p.x), y = sy(p.y);
      if (x < -radius || y < -radius || x > size.w + radius || y > size.h + radius) return;
      const l = look.get(p.id);
      ctx.globalAlpha = alpha * (fade ? (l?.alpha ?? 1) : 1);
      ctx.beginPath();
      ctx.arc(x, y, radius, 0, Math.PI * 2);
      if (l?.broken) {
        ctx.fillStyle = colours.surface;
        ctx.fill();
        ctx.lineWidth = 1.5;
        ctx.strokeStyle = colour;
      } else {
        ctx.fillStyle = colour;
        ctx.fill();
        ctx.lineWidth = 1;
        ctx.strokeStyle = colours.surface;
      }
      ctx.stroke();
    };
    ctx.globalAlpha = 1;
    const looseShown = k >= fitK.current * LOOSE_DOTS_FROM;
    for (const [topicId, points] of pointsByTopic) {
      const topic = topicId === null ? null : topicById.get(topicId);
      const shown = topic ? topic.r * k >= DOTS_FROM : looseShown;
      const colour = topic ? colourOf(topic.themeId) : colours.muted;
      for (const p of points) {
        const match = highlight?.has(p.id) ?? false;
        if (match || !shown || !inTime(p.id)) continue;
        dot(p, colour, DOT_RADIUS, highlight || (topic && dimmed(topic)) ? 0.3 : 1);
      }
    }
    ctx.globalAlpha = 1;
    if (highlight) {
      for (const p of data.points) {
        if (!highlight.has(p.id) || !inTime(p.id)) continue;
        const topic = p.topicId === null ? null : topicById.get(p.topicId);
        dot(p, topic ? colourOf(topic.themeId) : colours.muted, DOT_RADIUS + 1);
      }
    }
    const pickedPoint = picked !== null ? data.points.find((p) => p.id === picked) : undefined;
    if (pickedPoint) {
      ctx.globalAlpha = 1;
      ctx.beginPath();
      ctx.arc(sx(pickedPoint.x), sy(pickedPoint.y), DOT_RADIUS + 4.5, 0, Math.PI * 2);
      ctx.strokeStyle = colours.text;
      ctx.lineWidth = 2;
      ctx.stroke();
    }
    if (hover?.kind === "point") {
      const topic = hover.point.topicId === null ? null : topicById.get(hover.point.topicId);
      dot(hover.point, topic ? colourOf(topic.themeId) : colours.muted, DOT_RADIUS + 2.5, 1, false);
      ctx.globalAlpha = 1;
      ctx.beginPath();
      ctx.arc(sx(hover.point.x), sy(hover.point.y), DOT_RADIUS + 4.5, 0, Math.PI * 2);
      ctx.strokeStyle = colours.text;
      ctx.lineWidth = 1.5;
      ctx.stroke();
    }

    // Names: the most important first, none on top of another.
    const placed: { x0: number; y0: number; x1: number; y1: number }[] = [];
    const label = (text: string, x: number, y: number, font: string, colour: string, always = false) => {
      ctx.font = font;
      const w = ctx.measureText(text).width;
      const h = parseInt(font.match(/(\d+)px/)?.[1] ?? "12", 10);
      const box = { x0: x - w / 2 - 3, y0: y - h / 2 - 2, x1: x + w / 2 + 3, y1: y + h / 2 + 2 };
      if (!always) {
        if (box.x1 < 0 || box.y1 < 0 || box.x0 > size.w || box.y0 > size.h) return;
        if (placed.some((p) => box.x0 < p.x1 && box.x1 > p.x0 && box.y0 < p.y1 && box.y1 > p.y0)) return;
      }
      placed.push(box);
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.lineJoin = "round";
      ctx.lineWidth = 4;
      ctx.strokeStyle = colours.surface;
      ctx.strokeText(text, x, y);
      ctx.fillStyle = colour;
      ctx.fillText(text, x, y);
    };
    const short = (t: MapTopic) => (t.r * k >= 48 ? t.name : t.name.split(" · ")[0]);
    const topicFont = "12px system-ui, -apple-system, 'Segoe UI', sans-serif";
    ctx.globalAlpha = 1;
    const focused = focus !== null ? topicById.get(focus) : undefined;
    if (focused) label(focused.name, sx(focused.x), sy(focused.y), `600 ${topicFont}`, colours.text, true);
    if (focus !== null) {
      for (const n of linked.get(focus) ?? []) {
        const t = topicById.get(n.id);
        if (t) label(short(t), sx(t.x), sy(t.y), topicFont, colours.text);
      }
    }
    if (k < fitK.current * THEME_LABELS_UNTIL && focus === null) {
      for (const theme of themeSpots) {
        ctx.globalAlpha = hoverTheme !== null && hoverTheme !== theme.id ? 0.35 : 1;
        label(theme.name.toUpperCase(), sx(theme.x), sy(theme.y), "700 13px system-ui, -apple-system, 'Segoe UI', sans-serif", colours.text);
      }
    }
    for (const t of data.topics) {
      if (t.r * k < 7) continue;
      ctx.globalAlpha = dimmed(t) || (focus !== null && t.id !== focus) ? 0.45 : 1;
      label(short(t), sx(t.x), sy(t.y), topicFont, colours.text);
    }
    ctx.globalAlpha = 1;
  }, [colours, size, data, topicById, colourOf, pointsByTopic, highlight, highlightedTopics, hover, selected, hoverTheme, themeSpots, linked, picked, look, inTime, countThen]);

  const redraw = useCallback(() => {
    cancelAnimationFrame(frame.current);
    frame.current = requestAnimationFrame(draw);
  }, [draw]);
  useEffect(redraw, [redraw]);

  /** What is under the mouse: a bookmark dot (if dots show there), else a bubble. */
  const hitTest = useCallback(
    (mx: number, my: number): Hover => {
      const { k, tx, ty } = view.current;
      let best: MapPoint | null = null;
      let bestD = HIT_RADIUS;
      const looseShown = k >= fitK.current * LOOSE_DOTS_FROM;
      for (const p of data.points) {
        const topic = p.topicId === null ? null : topicById.get(p.topicId);
        const shown = (highlight?.has(p.id) ?? false) || (topic ? topic.r * k >= DOTS_FROM : looseShown);
        if (!shown || !inTime(p.id)) continue;
        const d = Math.hypot(p.x * k + tx - mx, p.y * k + ty - my);
        if (d < bestD) {
          bestD = d;
          best = p;
        }
      }
      if (best) return { kind: "point", point: best };
      const x = (mx - tx) / k;
      const y = (my - ty) / k;
      let topic: MapTopic | null = null;
      for (const t of data.topics) {
        if (Math.hypot(t.x - x, t.y - y) <= t.r && (!topic || t.r < topic.r)) topic = t;
      }
      return topic ? { kind: "topic", topic } : null;
    },
    [data, topicById, highlight, inTime],
  );

  const zoomAt = useCallback(
    (mx: number, my: number, factor: number) => {
      const v = view.current;
      const k = Math.min(fitK.current * MAX_ZOOM, Math.max(fitK.current * 0.5, v.k * factor));
      view.current = { k, tx: mx - (mx - v.tx) * (k / v.k), ty: my - (my - v.ty) * (k / v.k) };
      redraw();
    },
    [redraw],
  );

  // The wheel zooms at the mouse (a non-passive listener, so the page doesn't scroll).
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const rect = canvas.getBoundingClientRect();
      zoomAt(e.clientX - rect.left, e.clientY - rect.top, Math.exp(-e.deltaY * 0.0015));
    };
    canvas.addEventListener("wheel", onWheel, { passive: false });
    return () => canvas.removeEventListener("wheel", onWheel);
  }, [zoomAt]);

  /** Moves the view so a topic is in the middle, big enough to show its bookmarks. */
  const centreOn = useCallback(
    (t: MapTopic) => {
      const k = Math.max(view.current.k, Math.min(fitK.current * MAX_ZOOM, (Math.min(size.w, size.h) * 0.22) / t.r));
      view.current = { k, tx: size.w / 2 - t.x * k, ty: size.h / 2 - t.y * k };
      setSelected(t.id);
      setPicked(null);
      redraw();
    },
    [size, redraw],
  );

  const local = (e: React.PointerEvent | React.MouseEvent) => {
    const rect = e.currentTarget.getBoundingClientRect();
    return { x: e.clientX - rect.left, y: e.clientY - rect.top };
  };

  const onPointerDown = (e: React.PointerEvent<HTMLCanvasElement>) => {
    const p = local(e);
    drag.current = { x: p.x, y: p.y, moved: 0 };
    e.currentTarget.setPointerCapture(e.pointerId);
  };
  const onPointerMove = (e: React.PointerEvent<HTMLCanvasElement>) => {
    const p = local(e);
    setMouse(p);
    const d = drag.current;
    if (d) {
      const dx = p.x - d.x, dy = p.y - d.y;
      d.moved += Math.abs(dx) + Math.abs(dy);
      d.x = p.x;
      d.y = p.y;
      if (d.moved >= 4) {
        view.current = { ...view.current, tx: view.current.tx + dx, ty: view.current.ty + dy };
        setHover(null);
        redraw();
        return;
      }
    }
    const hit = hitTest(p.x, p.y);
    setHover((old) => {
      const same =
        (old === null && hit === null) ||
        (old?.kind === "topic" && hit?.kind === "topic" && old.topic.id === hit.topic.id) ||
        (old?.kind === "point" && hit?.kind === "point" && old.point.id === hit.point.id);
      return same ? old : hit;
    });
  };
  const onPointerUp = (e: React.PointerEvent<HTMLCanvasElement>) => {
    const d = drag.current;
    drag.current = null;
    if (!d || d.moved >= 4) return;
    const p = local(e);
    const hit = hitTest(p.x, p.y);
    // A dot opens the side panel with that bookmark on top (dots sit close
    // together, so a click opens nothing by itself).
    if (hit?.kind === "point") {
      setPicked(hit.point.id);
      setSelected(hit.point.topicId);
    } else {
      setPicked(null);
      setSelected(hit?.kind === "topic" ? hit.topic.id : null);
    }
  };
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "+" || e.key === "=") zoomAt(size.w / 2, size.h / 2, 1.4);
    else if (e.key === "-") zoomAt(size.w / 2, size.h / 2, 1 / 1.4);
    else if (e.key === "0") {
      fit();
      redraw();
    } else if (e.key === "Escape") {
      setSelected(null);
      setPicked(null);
    }
    else return;
    e.preventDefault();
  };

  const selectedTopic = selected !== null ? topicById.get(selected) : undefined;
  const pickedBookmark = picked !== null ? bookmarks.get(picked) : undefined;
  const closePanel = () => {
    setSelected(null);
    setPicked(null);
  };
  const panelItems = useMemo(() => {
    if (selected === null) return [];
    return (pointsByTopic.get(selected) ?? [])
      .map((p) => bookmarks.get(p.id))
      .filter((b): b is BookmarkItem => b !== undefined)
      .sort((a, b) => Number(highlight?.has(b.id) ?? 0) - Number(highlight?.has(a.id) ?? 0) || (a.title || a.url).localeCompare(b.title || b.url));
  }, [selected, pointsByTopic, bookmarks, highlight]);

  const looseCount = pointsByTopic.get(null)?.length ?? 0;
  const tooltip = (() => {
    if (!hover || drag.current) return null;
    if (hover.kind === "point") {
      const b = bookmarks.get(hover.point.id);
      if (!b) return null;
      const topic = hover.point.topicId === null ? null : topicById.get(hover.point.topicId);
      return (
        <>
          <div className="map-tip-title">{b.title || b.url}</div>
          <div className="map-tip-sub">{b.host}</div>
          <div className="map-tip-sub">
            {b.health ? STATUS_LABEL[b.health.status] : "Not checked yet"}
            {b.addedAt !== null && ` · saved ${formatAge(b.addedAt, now)}`}
          </div>
          <div className="map-tip-sub">{topic ? topic.name : "Not in a topic"} · click for details</div>
        </>
      );
    }
    const t = hover.topic;
    return (
      <>
        <div className="map-tip-title">{t.name}</div>
        <div className="map-tip-sub">
          {countThen !== null
            ? `${formatNumber(countThen.get(t.id) ?? 0)} of ${formatNumber(t.count)} bookmarks saved by ${untilYear}`
            : `${formatNumber(t.count)} bookmarks`}{" "}
          · {themeById.get(t.themeId)?.name ?? "Theme"}
        </div>
        {(brokenIn.get(t.id) ?? 0) > 0 && (
          <div className="map-tip-sub">{formatNumber(brokenIn.get(t.id) ?? 0)} broken links</div>
        )}
        {t.keywords.length > 3 && <div className="map-tip-sub">Also: {t.keywords.slice(3, 8).join(", ")}</div>}
      </>
    );
  })();

  return (
    <div className="map-view">
      <div className="map-legend" aria-label="Themes">
        {themeSpots.map((theme) => (
          <span
            key={theme.id}
            className="legend-item"
            onMouseEnter={() => setHoverTheme(theme.id)}
            onMouseLeave={() => setHoverTheme(null)}
          >
            <span className="swatch" style={{ background: colourOf(theme.id) }} />
            {theme.name}
          </span>
        ))}
        {looseCount > 0 && (
          <span className="legend-item muted">
            <span className="swatch dot" style={{ background: colours?.muted }} />
            Not in a topic
          </span>
        )}
        <span className="legend-item muted" title="Dead, probably gone, or the domain is for sale">
          <span className="swatch dot hollow" />
          Broken link
        </span>
        <span className="legend-item muted" title="The older a bookmark, the fainter its dot (15 years or more: faintest)">
          <span className="swatch dot faded" />
          Faint: saved long ago
        </span>
      </div>
      <div className="map-area" ref={wrapRef}>
        <canvas
          ref={canvasRef}
          className={`map-canvas ${hover ? "pointing" : ""}`}
          style={{ width: size.w, height: size.h }}
          tabIndex={0}
          role="img"
          aria-label={`Map of ${data.topics.length} topics: similar topics sit close together, lines join related ones. The list view shows the same bookmarks as text.`}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerUp}
          onPointerLeave={() => setHover(null)}
          onDoubleClick={(e) => {
            const p = local(e);
            zoomAt(p.x, p.y, 2);
          }}
          onKeyDown={onKeyDown}
        />
        {tooltip && (
          <div
            className="map-tip"
            style={{
              left: Math.min(mouse.x + 14, size.w - 280),
              top: mouse.y + 16 > size.h - 90 ? mouse.y - 90 : mouse.y + 16,
            }}
          >
            {tooltip}
          </div>
        )}
        {years && years.first < years.last && (
          <div className="map-time">
            <label htmlFor="map-time" className="small">
              {untilYear === null ? "All bookmarks" : `Saved by the end of ${untilYear}`}
            </label>
            <input
              id="map-time"
              type="range"
              min={years.first}
              max={years.last}
              value={untilYear ?? years.last}
              onChange={(e) => {
                const year = Number(e.currentTarget.value);
                setUntilYear(year >= years.last ? null : year);
              }}
              aria-valuetext={untilYear === null ? "All bookmarks" : `Saved by the end of ${untilYear}`}
            />
            <span className="map-time-ends muted small">
              <span>{years.first}</span>
              <span>now</span>
            </span>
          </div>
        )}
        <div className="map-zoom">
          <button className="secondary compact" onClick={() => zoomAt(size.w / 2, size.h / 2, 1.5)} aria-label="Zoom in">
            +
          </button>
          <button className="secondary compact" onClick={() => zoomAt(size.w / 2, size.h / 2, 1 / 1.5)} aria-label="Zoom out">
            −
          </button>
          <button
            className="secondary compact"
            onClick={() => {
              fit();
              setSelected(null);
              redraw();
            }}
          >
            Whole map
          </button>
        </div>
        <p className="map-hint muted small">Scroll to zoom · drag to move · click a bubble for its bookmarks</p>

        {(selectedTopic || pickedBookmark) && (
          <aside className="map-panel">
            {pickedBookmark && (
              <>
              <div className="map-picked">
                <div className="map-panel-title">
                  <strong className="map-picked-title">{pickedBookmark.title || pickedBookmark.url}</strong>
                  <span className="muted small">{pickedBookmark.host}</span>
                </div>
                <button className="primary compact" onClick={() => onOpen(pickedBookmark.url)}>
                  Open
                </button>
                {!selectedTopic && (
                  <button className="link" onClick={closePanel} aria-label="Close">
                    ✕
                  </button>
                )}
              </div>
              <BookmarkDetails
                bookmark={pickedBookmark}
                places={placesOf(pickedBookmark)}
                now={now}
                onOpen={onOpen}
                onSetWorks={onSetWorks}
                writerInstalled={writerInstalled}
              />
              </>
            )}
            {selectedTopic && (
            <>
            <div className="map-panel-head">
              <span className="swatch" style={{ background: colourOf(selectedTopic.themeId) }} />
              <div className="map-panel-title">
                <strong>{selectedTopic.name}</strong>
                <span className="muted small">
                  {formatNumber(selectedTopic.count)} bookmarks · {themeById.get(selectedTopic.themeId)?.name}
                </span>
              </div>
              <button className="link" onClick={closePanel} aria-label="Close">
                ✕
              </button>
            </div>
            {selectedTopic.keywords.length > 0 && (
              <p className="muted small map-panel-words">{selectedTopic.keywords.join(", ")}</p>
            )}
            {(linked.get(selectedTopic.id) ?? []).length > 0 && (
              <div className="map-panel-related">
                <span className="muted small">Similar topics:</span>
                {(linked.get(selectedTopic.id) ?? []).map((n) => {
                  const t = topicById.get(n.id);
                  return (
                    t && (
                      <button key={n.id} className="topic-tag" onClick={() => centreOn(t)}>
                        {t.name.split(" · ")[0]}
                      </button>
                    )
                  );
                })}
              </div>
            )}
            <button className="secondary compact" onClick={() => onShowTopic(selectedTopic.id)}>
              Show in list
            </button>
            <ul className="map-panel-list">
              {panelItems.slice(0, PANEL_LIMIT).map((b) => (
                <li key={b.id} className={highlight?.has(b.id) ? "match" : ""}>
                  <button className="link map-panel-link" onClick={() => onOpen(b.url)} title={b.url}>
                    {b.title || b.url}
                  </button>
                  <span className="muted small">{b.host}</span>
                </li>
              ))}
            </ul>
            {panelItems.length > PANEL_LIMIT && (
              <p className="muted small">
                And {formatNumber(panelItems.length - PANEL_LIMIT)} more: use “Show in list”.
              </p>
            )}
            </>
            )}
          </aside>
        )}
      </div>
    </div>
  );
}

/** What the app knows about one bookmark: summary, age, link health, where it is saved. */
function BookmarkDetails({
  bookmark: b,
  places,
  now,
  onOpen,
  onSetWorks,
  writerInstalled,
}: {
  bookmark: BookmarkItem;
  places: string[];
  now: number;
  onOpen: (url: string) => void;
  onSetWorks: (b: BookmarkItem, works: boolean) => void;
  writerInstalled: boolean;
}) {
  const h = b.health;
  // The writing AI's summary: kept from before, or written now (a few seconds).
  const [written, setWritten] = useState<{ id: number; text: string | null } | null>(null);
  useEffect(() => {
    if (!writerInstalled) return;
    let current = true;
    setWritten(null);
    api
      .bookmarkSummary(b.id)
      .then((text) => current && setWritten({ id: b.id, text }))
      .catch(() => current && setWritten({ id: b.id, text: null }));
    return () => {
      current = false;
    };
  }, [b.id, writerInstalled]);
  const writing = writerInstalled && written?.id !== b.id;
  const aiText = written?.id === b.id ? written.text : null;
  return (
    <div className="map-details small">
      {aiText ? (
        <p className="map-details-summary" title="Written by the writing AI on this computer">
          {aiText}
        </p>
      ) : writing ? (
        <p className="map-details-summary muted">Writing a summary…</p>
      ) : (
        b.summary && <p className="map-details-summary">{b.summary}</p>
      )}
      <dl>
        <dt>Saved</dt>
        <dd>
          {b.addedAt !== null ? (
            <span title={formatDate(b.addedAt)}>
              {formatAge(b.addedAt, now)}, {formatDate(b.addedAt)}
            </span>
          ) : (
            <span className="muted">Date unknown</span>
          )}
        </dd>
        <dt>Link</dt>
        <dd>
          {h ? (
            <>
              <span className={`health ${STATUS_TONE[h.status]}`}>{STATUS_LABEL[h.status]}</span>
              {(h.reason || h.foundStatus !== null) && <span className="muted"> {healthReason(h)}</span>}
              {h.brokeAt !== null && (
                <span className="muted" title={formatDate(h.brokeAt)}>
                  {" "}
                  · stopped working {formatAge(h.brokeAt, now)}
                </span>
              )}
              <span className="muted"> · checked {formatAge(h.checkedAt, now)}</span>
              <span className="map-details-links">
                {h.status === "redirected" && h.finalUrl && (
                  <button className="link" title={h.finalUrl} onClick={() => onOpen(h.finalUrl!)}>
                    Open new address
                  </button>
                )}
                {h.rescuedUrl && (
                  <button className="link" title={h.rescuedUrl} onClick={() => onOpen(h.rescuedUrl!)}>
                    {h.rescueIsHome ? "Open the website's home page" : "Try shorter link"}
                  </button>
                )}
                {h.archiveUrl && (
                  <button className="link" title={h.archiveUrl} onClick={() => onOpen(h.archiveUrl!)}>
                    Archived copy
                  </button>
                )}
                {isGone(h.status) && (
                  <button
                    className="link"
                    title="Counts this link as working from now on, whatever later checks say"
                    onClick={() => onSetWorks(b, true)}
                  >
                    This link works
                  </button>
                )}
                {h.foundStatus !== null && (
                  <button className="link" onClick={() => onSetWorks(b, false)}>
                    Undo “this link works”
                  </button>
                )}
              </span>
            </>
          ) : (
            <span className="muted">Not checked yet</span>
          )}
        </dd>
        <dt>Saved in</dt>
        <dd>
          {places.length > 0 ? (
            places.map((p, i) => (
              <div key={i} className="map-details-place">
                {p}
              </div>
            ))
          ) : (
            <span className="muted">Unknown</span>
          )}
        </dd>
      </dl>
    </div>
  );
}
