import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AppState,
  CalendarInfo,
  ContactRow,
  EventsPage,
  ExportConfig,
  ExportProgress,
  ExportReport,
  HeatCell,
  HistoryCategory,
  HistoryItem,
  IngestProgress,
  KeepNote,
  LabelInfo,
  LocDay,
  LocDayDetail,
  LocPlace,
  LocSummary,
  MailFull,
  MailRow,
  MediaDetail,
  MediaItem,
  PhotosSummary,
  ServiceInfo,
} from "./types";

export const getState = () => invoke<AppState>("get_state");
export const startIngest = (dir: string) => invoke<void>("start_ingest", { dir });
export const rescan = () => invoke<void>("rescan");
export const getServices = () => invoke<ServiceInfo[]>("get_services");

export const photosSummary = () => invoke<PhotosSummary>("photos_summary");
export const photosPage = (offset: number, limit: number) =>
  invoke<MediaItem[]>("photos_page", { offset, limit });
export const photoDetail = (id: number) => invoke<MediaDetail>("photo_detail", { id });

export const mailLabels = () => invoke<LabelInfo[]>("mail_labels");
export const mailList = (labelId: number | null, offset: number, limit: number) =>
  invoke<{ rows: MailRow[]; total: number }>("mail_list", { labelId, offset, limit });
export const mailMessage = (id: number) => invoke<MailFull>("mail_message", { id });

export const contactsList = (search: string) =>
  invoke<ContactRow[]>("contacts_list", { search });

export const calendarsList = () => invoke<CalendarInfo[]>("calendars_list");
export const eventsPage = (calendarName: string | null, offset: number, limit: number) =>
  invoke<EventsPage>("events_page", {
    calendarName,
    offset,
    limit,
  });

export const keepNotes = (label: string | null, includeArchived: boolean) =>
  invoke<KeepNote[]>("keep_notes", { label, includeArchived });

export const historyCategories = () => invoke<HistoryCategory[]>("history_categories");
export const historyPage = (
  category: string,
  offset: number,
  limit: number,
  search: string,
) =>
  invoke<{ rows: HistoryItem[]; total: number }>("history_page", {
    category,
    offset,
    limit,
    search,
  });

export const locationSummary = () => invoke<LocSummary>("location_summary");
export const locationDays = (ym: string) => invoke<LocDay[]>("location_days", { ym });
export const locationDay = (day: string) => invoke<LocDayDetail>("location_day", { day });
export const locationHeat = (
  zoom: number,
  minLat: number,
  minLon: number,
  maxLat: number,
  maxLon: number,
) =>
  invoke<HeatCell[]>("location_heat", { zoom, minLat, minLon, maxLat, maxLon });
export const locationPlaces = (search: string, limit: number) =>
  invoke<LocPlace[]>("location_places", { search, limit });

export const exportStart = (config: ExportConfig) => invoke<void>("export_start", { config });
export const exportLastReport = () => invoke<ExportReport | null>("export_last_report");

export const onIngestProgress = (cb: (p: IngestProgress) => void): Promise<UnlistenFn> =>
  listen<IngestProgress>("ingest-progress", (e) => cb(e.payload));
export const onIngestDone = (cb: () => void): Promise<UnlistenFn> =>
  listen("ingest-done", () => cb());
export const onIngestError = (cb: (msg: string) => void): Promise<UnlistenFn> =>
  listen<string>("ingest-error", (e) => cb(e.payload));
export const onExportProgress = (cb: (p: ExportProgress) => void): Promise<UnlistenFn> =>
  listen<ExportProgress>("export-progress", (e) => cb(e.payload));
export const onExportDone = (cb: () => void): Promise<UnlistenFn> =>
  listen("export-done", () => cb());
export const onExportError = (cb: (msg: string) => void): Promise<UnlistenFn> =>
  listen<string>("export-error", (e) => cb(e.payload));

/** URL for streaming media bytes out of the archives via the takein:// protocol. */
export const mediaUrl = (id: number) => `http://takein.localhost/media/${id}`;
export const thumbUrl = (id: number, size = 256) =>
  `http://takein.localhost/thumb/${id}?size=${size}`;
export const attachmentUrl = (fileId: number) =>
  `http://takein.localhost/file/${fileId}`;
export const mailAttachmentUrl = (messageId: number, index: number) =>
  `http://takein.localhost/mail-att/${messageId}?i=${index}`;
export const saveAttachment = (messageId: number, index: number, destPath: string) =>
  invoke<void>("save_attachment", { messageId, index, destPath });
export const contactPhotoUrl = (contactId: number) =>
  `http://takein.localhost/contact-photo/${contactId}`;
