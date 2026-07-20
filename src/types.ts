// Shared types mirroring the Rust command layer (crates/takein-core).

export type AppPhase = "empty" | "ingesting" | "ready";

export interface ArchiveInfo {
  id: number;
  path: string;
  size: number;
  status: string;
  entryCount: number;
}

export interface CorpusInfo {
  sourceDir: string;
  archives: ArchiveInfo[];
}

export interface AppState {
  phase: AppPhase;
  corpus: CorpusInfo | null;
}

export interface HealthNote {
  level: "good" | "info" | "warn";
  text: string;
}

export interface ServiceInfo {
  id: number;
  kind: string;
  displayName: string;
  rootPath: string;
  itemCount: number;
  totalSize: number;
  dateMin: number | null;
  dateMax: number | null;
  health: HealthNote[];
}

export interface IngestProgress {
  stage: string;
  archive: string;
  done: number;
  total: number;
  note: string;
}

// ---- Photos ----
export interface MediaItem {
  id: number;
  fileName: string;
  takenAt: number | null;
  isVideo: boolean;
  isEdited: boolean;
  width: number | null;
  height: number | null;
}

export interface MediaDetail extends MediaItem {
  entryPath: string;
  archivePath: string;
  takenSrc: string;
  lat: number | null;
  lon: number | null;
  description: string | null;
  favorited: boolean;
  albums: string[];
  sidecarPath: string | null;
  originalId: number | null;
  editedId: number | null;
  motionPartnerId: number | null;
  sizeBytes: number;
  mime: string;
}

export interface TimelineMonth {
  ym: string; // "2023-07"
  count: number;
  startIndex: number;
}

export interface PhotosSummary {
  total: number;
  months: TimelineMonth[];
}

// ---- Mail ----
export interface LabelInfo {
  id: number;
  name: string;
  count: number;
}

export interface MailRow {
  id: number;
  date: number | null;
  fromAddr: string;
  subject: string;
}

export interface MailFull {
  id: number;
  date: number | null;
  fromAddr: string;
  toAddr: string;
  subject: string;
  labels: string[];
  bodyHtml: string | null;
  bodyText: string | null;
  attachments: { name: string; mime: string; sizeBytes: number }[];
}

// ---- Contacts ----
export interface ContactRow {
  id: number;
  displayName: string;
  groupName: string;
  emails: string[];
  phones: string[];
  orgs: string[];
  hasPhoto: boolean;
}

// ---- Calendar ----
export interface CalendarInfo {
  name: string;
  count: number;
}

export interface EventRow {
  id: number;
  calendarName: string;
  start: number;
  end: number | null;
  allDay: boolean;
  summary: string;
  location: string | null;
  isRecurringInstance: boolean;
}

export interface EventsPage {
  rows: EventRow[];
  total: number;
  futureCount: number;
}

// ---- Keep ----
export interface KeepNote {
  id: number;
  title: string;
  textContent: string | null;
  listItems: { text: string; checked: boolean }[] | null;
  color: string;
  pinned: boolean;
  archived: boolean;
  trashed: boolean;
  labels: string[];
  editedAt: number | null;
  attachments: { fileId: number; mime: string; name: string }[];
}

// ---- Histories ----
export interface HistoryCategory {
  category: string;
  count: number;
  dateMin: number | null;
  dateMax: number | null;
}

export interface HistoryItem {
  id: number;
  category: string;
  ts: number | null;
  title: string;
  url: string | null;
  subtitle: string | null;
  detail: Record<string, unknown> | null;
}

// ---- Export ----
export interface ExportConfig {
  dest: string;
  photos: boolean;
  photosPreferEdited: boolean;
  photosKeepOriginals: boolean;
  mail: boolean;
  mailFormat: "mbox" | "eml";
  contacts: boolean;
  calendar: boolean;
  keep: boolean;
  histories: boolean;
}

export interface ExportProgress {
  stage: string;
  done: number;
  total: number;
  note: string;
}

export interface ExportReport {
  dest: string;
  startedAt: number;
  finishedAt: number;
  sections: {
    name: string;
    written: number;
    skipped: number;
    notes: string[];
  }[];
}

export interface LocMonth {
  ym: string;
  dayCount: number;
  distanceM: number;
}

export interface LocSummary {
  pointCount: number;
  visitCount: number;
  tripCount: number;
  dateMin: number | null;
  dateMax: number | null;
  months: LocMonth[];
  centerLat: number;
  centerLon: number;
}

export interface LocDay {
  day: string;
  pointCount: number;
  visitCount: number;
  tripCount: number;
  distanceM: number;
}

export interface LocVisit {
  id: number;
  tsStart: number;
  tsEnd: number;
  lat: number;
  lon: number;
  name: string | null;
  address: string | null;
  confidence: number | null;
}

export interface LocTrip {
  id: number;
  tsStart: number;
  tsEnd: number;
  activity: string;
  distanceM: number | null;
  path: [number, number][];
}

export interface LocDayDetail {
  day: string;
  visits: LocVisit[];
  trips: LocTrip[];
  track: [number, number, number][];
}

export interface HeatCell {
  lat: number;
  lon: number;
  cnt: number;
}

export interface LocPlace {
  name: string;
  address: string | null;
  lat: number;
  lon: number;
  visitCount: number;
  totalSecs: number;
  lastVisit: number;
}
