import { useEffect, useMemo, useRef, useState } from "react";
import maplibregl from "maplibre-gl";
import "maplibre-gl/dist/maplibre-gl.css";
import { feature } from "topojson-client";
import countriesTopo from "world-atlas/countries-50m.json";
import { locationDay, locationDays, locationHeat, locationSummary } from "../ipc";
import type { LocDay, LocDayDetail, LocSummary } from "../types";
import { EmptyTab, Spinner } from "../components/ui";
import { IconChevronRight, IconLocation } from "../icons";

/** Activity → line color (warm palette, matches the app's design language). */
const ACTIVITY_COLORS: Record<string, string> = {
  drive: "#c2703e",
  walk: "#7d9270",
  run: "#7d9270",
  cycle: "#8f7fb8",
  bus: "#b08a3e",
  train: "#b08a3e",
  transit: "#b08a3e",
  flight: "#5f87a8",
  motorcycle: "#c2703e",
  boat: "#5f87a8",
  ski: "#5f87a8",
};
const ACTIVITY_FALLBACK = "#a2937e";

const MONTH_NAMES = [
  "January", "February", "March", "April", "May", "June",
  "July", "August", "September", "October", "November", "December",
];
const fmtYm = (ym: string) =>
  `${MONTH_NAMES[Number(ym.slice(5, 7)) - 1] ?? ym} ${ym.slice(0, 4)}`;
const fmtTime = (ts: number) =>
  new Date(ts * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
const fmtKm = (m: number) => (m >= 1000 ? `${(m / 1000).toFixed(m >= 10000 ? 0 : 1)} km` : `${m} m`);

export function PlacesTab() {
  const [summary, setSummary] = useState<LocSummary | null>(null);
  const [selectedDay, setSelectedDay] = useState<string | null>(null);
  const [dayDetail, setDayDetail] = useState<LocDayDetail | null>(null);
  const mapContainer = useRef<HTMLDivElement>(null);
  const mapRef = useRef<maplibregl.Map | null>(null);
  const mapReady = useRef(false);
  const mode = useRef<"heat" | "day">("heat");

  useEffect(() => {
    locationSummary().then(setSummary);
  }, []);

  const hasData =
    summary !== null && summary.pointCount + summary.visitCount + summary.tripCount > 0;

  // ---- map lifecycle ----
  useEffect(() => {
    if (!hasData || !mapContainer.current || mapRef.current) return;
    const countries = feature(
      countriesTopo,
      (countriesTopo as { objects: { countries: unknown } }).objects.countries,
    );
    const map = new maplibregl.Map({
      container: mapContainer.current,
      attributionControl: false,
      center: [summary!.centerLon || 0, summary!.centerLat || 20],
      zoom: summary!.centerLat ? 4.5 : 1.5,
      style: {
        version: 8,
        sources: {},
        layers: [
          // Warm "paper map" look: parchment water, cream land, soft borders.
          { id: "bg", type: "background", paint: { "background-color": "#e9e2d0" } },
        ],
      },
    });
    map.addControl(new maplibregl.NavigationControl({ showCompass: false }), "top-right");
    map.on("load", () => {
      map.addSource("countries", { type: "geojson", data: countries });
      map.addLayer({
        id: "land",
        type: "fill",
        source: "countries",
        paint: { "fill-color": "#faf6f0" },
      });
      map.addLayer({
        id: "borders",
        type: "line",
        source: "countries",
        paint: { "line-color": "#d8cdb8", "line-width": 0.8 },
      });
      const empty: GeoJSON.FeatureCollection = { type: "FeatureCollection", features: [] };
      map.addSource("heat", { type: "geojson", data: empty });
      map.addLayer({
        id: "heat",
        type: "heatmap",
        source: "heat",
        paint: {
          "heatmap-weight": ["get", "w"],
          "heatmap-intensity": ["interpolate", ["linear"], ["zoom"], 2, 0.7, 12, 2.2],
          "heatmap-radius": ["interpolate", ["linear"], ["zoom"], 2, 14, 14, 32],
          "heatmap-color": [
            "interpolate", ["linear"], ["heatmap-density"],
            0, "rgba(194,112,62,0)",
            0.2, "rgba(244,227,213,0.55)",
            0.45, "rgba(216,152,96,0.75)",
            0.7, "rgba(194,112,62,0.85)",
            1, "rgba(139,69,33,0.95)",
          ],
        },
      });
      map.addSource("track", { type: "geojson", data: empty });
      map.addLayer({
        id: "track",
        type: "line",
        source: "track",
        paint: {
          "line-color": "#a2937e",
          "line-width": 1.6,
          "line-dasharray": [1.5, 1.5],
          "line-opacity": 0.8,
        },
      });
      map.addSource("trips", { type: "geojson", data: empty });
      map.addLayer({
        id: "trips",
        type: "line",
        source: "trips",
        layout: { "line-cap": "round", "line-join": "round" },
        paint: {
          "line-color": [
            "match", ["get", "activity"],
            ...Object.entries(ACTIVITY_COLORS).flat(),
            ACTIVITY_FALLBACK,
          ] as never,
          "line-width": 3,
          "line-opacity": 0.85,
        },
      });
      map.addSource("visits", { type: "geojson", data: empty });
      map.addLayer({
        id: "visits",
        type: "circle",
        source: "visits",
        paint: {
          "circle-radius": 7,
          "circle-color": "#c2703e",
          "circle-stroke-color": "#ffffff",
          "circle-stroke-width": 2,
        },
      });
      map.on("click", "visits", (e) => {
        const f = e.features?.[0];
        if (!f) return;
        const p = f.properties as { name?: string; time?: string };
        new maplibregl.Popup({ closeButton: false, offset: 10 })
          .setLngLat((f.geometry as GeoJSON.Point).coordinates as [number, number])
          .setHTML(
            `<div style="font:12.5px system-ui;color:#3d3428"><b>${escapeHtml(
              p.name || "Unnamed place",
            )}</b><br>${escapeHtml(p.time || "")}</div>`,
          )
          .addTo(map);
      });
      map.on("mouseenter", "visits", () => (map.getCanvas().style.cursor = "pointer"));
      map.on("mouseleave", "visits", () => (map.getCanvas().style.cursor = ""));
      map.on("moveend", () => {
        if (mode.current === "heat") refreshHeat(map);
      });
      mapReady.current = true;
      refreshHeat(map);
    });
    mapRef.current = map;
    return () => {
      mapReady.current = false;
      map.remove();
      mapRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hasData]);

  // ---- mode switches ----
  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady.current) return;
    if (selectedDay === null) {
      mode.current = "heat";
      setDayDetail(null);
      setDaySources(map, null);
      setHeatVisible(map, true);
      refreshHeat(map);
    } else {
      mode.current = "day";
      setHeatVisible(map, false);
      locationDay(selectedDay).then((d) => {
        setDayDetail(d);
        const m = mapRef.current;
        if (m && mapReady.current) setDaySources(m, d);
      });
    }
  }, [selectedDay]);

  if (summary === null) {
    return (
      <div className="h-full flex items-center justify-center">
        <Spinner size={26} />
      </div>
    );
  }
  if (!hasData) {
    return (
      <EmptyTab icon={<IconLocation size={26} />} title="No location history found">
        This export has no Timeline data. Since 2024 Google keeps it on your phone — get
        it via Google Maps → Settings → Personal content → Export Timeline data.
      </EmptyTab>
    );
  }

  return (
    <div className="h-full flex min-w-0">
      <Sidebar
        summary={summary}
        selectedDay={selectedDay}
        dayDetail={dayDetail}
        onSelectDay={setSelectedDay}
        onFlyTo={(lat, lon) =>
          mapRef.current?.flyTo({ center: [lon, lat], zoom: 15, duration: 800 })
        }
      />
      <div ref={mapContainer} className="flex-1 min-w-0" />
    </div>
  );
}

function escapeHtml(s: string): string {
  return s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
}

function setHeatVisible(map: maplibregl.Map, visible: boolean) {
  if (map.getLayer("heat")) {
    map.setLayoutProperty("heat", "visibility", visible ? "visible" : "none");
  }
}

async function refreshHeat(map: maplibregl.Map) {
  const b = map.getBounds();
  const cells = await locationHeat(
    map.getZoom(),
    b.getSouth(),
    b.getWest(),
    b.getNorth(),
    b.getEast(),
  );
  if (!map.getSource("heat")) return;
  const max = cells.reduce((m, c) => Math.max(m, c.cnt), 1);
  const fc: GeoJSON.FeatureCollection = {
    type: "FeatureCollection",
    features: cells.map((c) => ({
      type: "Feature",
      geometry: { type: "Point", coordinates: [c.lon, c.lat] },
      properties: { w: Math.log1p(c.cnt) / Math.log1p(max) },
    })),
  };
  (map.getSource("heat") as maplibregl.GeoJSONSource).setData(fc);
}

/** Push (or clear) the selected day's geometry into the map sources. */
function setDaySources(map: maplibregl.Map, d: LocDayDetail | null) {
  const empty: GeoJSON.FeatureCollection = { type: "FeatureCollection", features: [] };
  const track: GeoJSON.FeatureCollection = !d || d.track.length < 2
    ? empty
    : {
        type: "FeatureCollection",
        features: [{
          type: "Feature",
          geometry: {
            type: "LineString",
            coordinates: d.track.map(([, lat, lon]) => [lon, lat]),
          },
          properties: {},
        }],
      };
  const trips: GeoJSON.FeatureCollection = !d
    ? empty
    : {
        type: "FeatureCollection",
        features: d.trips
          .filter((t) => t.path.length >= 2)
          .map((t) => ({
            type: "Feature",
            geometry: {
              type: "LineString",
              coordinates: t.path.map(([lat, lon]) => [lon, lat]),
            },
            properties: { activity: t.activity },
          })),
      };
  const visits: GeoJSON.FeatureCollection = !d
    ? empty
    : {
        type: "FeatureCollection",
        features: d.visits.map((v) => ({
          type: "Feature",
          geometry: { type: "Point", coordinates: [v.lon, v.lat] },
          properties: {
            name: v.name || v.address || "Unnamed place",
            time: `${fmtTime(v.tsStart)} – ${fmtTime(v.tsEnd)}`,
          },
        })),
      };
  (map.getSource("track") as maplibregl.GeoJSONSource | undefined)?.setData(track);
  (map.getSource("trips") as maplibregl.GeoJSONSource | undefined)?.setData(trips);
  (map.getSource("visits") as maplibregl.GeoJSONSource | undefined)?.setData(visits);

  if (d) {
    const pts: [number, number][] = [
      ...d.track.map(([, lat, lon]) => [lon, lat] as [number, number]),
      ...d.trips.flatMap((t) => t.path.map(([lat, lon]) => [lon, lat] as [number, number])),
      ...d.visits.map((v) => [v.lon, v.lat] as [number, number]),
    ];
    if (pts.length > 0) {
      const lons = pts.map((p) => p[0]);
      const lats = pts.map((p) => p[1]);
      map.fitBounds(
        [
          [Math.min(...lons), Math.min(...lats)],
          [Math.max(...lons), Math.max(...lats)],
        ],
        { padding: 60, maxZoom: 15, duration: 800 },
      );
    }
  }
}

function Sidebar(props: {
  summary: LocSummary;
  selectedDay: string | null;
  dayDetail: LocDayDetail | null;
  onSelectDay: (day: string | null) => void;
  onFlyTo: (lat: number, lon: number) => void;
}) {
  const { summary } = props;
  const months = useMemo(() => [...summary.months].reverse(), [summary.months]);
  const [openYm, setOpenYm] = useState<string | null>(null);
  const [days, setDays] = useState<Map<string, LocDay[]>>(new Map());

  const toggleMonth = (ym: string) => {
    const next = openYm === ym ? null : ym;
    setOpenYm(next);
    if (next && !days.has(next)) {
      locationDays(next).then((ds) =>
        setDays((m) => new Map(m).set(next, ds)),
      );
    }
  };

  return (
    <div className="w-64 shrink-0 border-r border-line/60 flex flex-col">
      <div className="px-4 pt-4 pb-3 border-b border-line/60">
        <button
          onClick={() => props.onSelectDay(null)}
          className={`w-full text-left rounded-xl px-3 py-2 transition-colors ${
            props.selectedDay === null
              ? "bg-clay-soft text-clay-deep"
              : "hover:bg-parchment-deep"
          }`}
        >
          <div className="text-[13.5px] font-medium">Everywhere you've been</div>
          <div className="text-[11.5px] text-ink-faint mt-0.5">
            {summary.pointCount.toLocaleString()} points · {summary.visitCount.toLocaleString()}{" "}
            visits
          </div>
        </button>
      </div>
      <div className="flex-1 overflow-y-auto py-2 px-2">
        {months.map((m) => (
          <div key={m.ym}>
            <button
              onClick={() => toggleMonth(m.ym)}
              className="w-full flex items-center gap-1.5 px-2 py-1.5 rounded-lg text-[13px] text-ink-soft hover:bg-parchment-deep transition-colors"
            >
              <IconChevronRight
                size={12}
                className={`transition-transform shrink-0 ${openYm === m.ym ? "rotate-90" : ""}`}
              />
              <span className="flex-1 text-left">{fmtYm(m.ym)}</span>
              <span className="text-[11px] text-ink-faint tabular-nums">{m.dayCount}d</span>
            </button>
            {openYm === m.ym && (
              <div className="ml-3 mb-1">
                {(days.get(m.ym) ?? []).map((d) => (
                  <button
                    key={d.day}
                    onClick={() => props.onSelectDay(d.day)}
                    className={`w-full flex items-baseline gap-2 px-2.5 py-1 rounded-lg text-[12.5px] transition-colors ${
                      props.selectedDay === d.day
                        ? "bg-clay-soft text-clay-deep font-medium"
                        : "text-ink-soft hover:bg-parchment-deep"
                    }`}
                  >
                    <span className="tabular-nums">{d.day.slice(8)}</span>
                    <span className="text-[11px] text-ink-faint flex-1 text-left">
                      {weekdayOf(d.day)}
                    </span>
                    {d.visitCount > 0 && (
                      <span className="text-[10.5px] text-ink-faint">{d.visitCount} places</span>
                    )}
                    {d.distanceM > 0 && (
                      <span className="text-[10.5px] text-ink-faint tabular-nums">
                        {fmtKm(d.distanceM)}
                      </span>
                    )}
                  </button>
                ))}
              </div>
            )}
          </div>
        ))}
      </div>
      {props.selectedDay && props.dayDetail && (
        <div className="max-h-[45%] overflow-y-auto border-t border-line/60 px-3 py-2.5">
          <div className="text-[11px] uppercase tracking-wider text-ink-faint mb-1.5">
            {props.selectedDay}
          </div>
          {props.dayDetail.visits.length === 0 && (
            <div className="text-[12px] text-ink-faint py-1">No recognized places this day</div>
          )}
          {props.dayDetail.visits.map((v) => (
            <button
              key={v.id}
              onClick={() => props.onFlyTo(v.lat, v.lon)}
              className="w-full text-left px-2 py-1.5 rounded-lg hover:bg-parchment-deep transition-colors"
            >
              <div className="text-[12.5px] truncate">
                {v.name || v.address || "Unnamed place"}
              </div>
              <div className="text-[11px] text-ink-faint tabular-nums">
                {fmtTime(v.tsStart)} – {fmtTime(v.tsEnd)}
              </div>
            </button>
          ))}
          {props.dayDetail.trips.length > 0 && (
            <div className="mt-1.5 pt-1.5 border-t border-line/40">
              {props.dayDetail.trips.map((t) => (
                <div key={t.id} className="flex items-center gap-2 px-2 py-1 text-[11.5px]">
                  <span
                    className="w-2.5 h-2.5 rounded-full shrink-0"
                    style={{ background: ACTIVITY_COLORS[t.activity] ?? ACTIVITY_FALLBACK }}
                  />
                  <span className="text-ink-soft capitalize flex-1">{t.activity}</span>
                  <span className="text-ink-faint tabular-nums">
                    {t.distanceM ? fmtKm(t.distanceM) : ""}
                  </span>
                  <span className="text-ink-faint tabular-nums">{fmtTime(t.tsStart)}</span>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function weekdayOf(day: string): string {
  return new Date(`${day}T12:00:00`).toLocaleDateString([], { weekday: "short" });
}
