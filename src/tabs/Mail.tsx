import { useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { save } from "@tauri-apps/plugin-dialog";
import { mailAttachmentUrl, mailLabels, mailList, mailMessage, saveAttachment } from "../ipc";
import type { LabelInfo, MailFull, MailRow } from "../types";
import { EmptyTab, Spinner, fmtBytes, fmtDateTime } from "../components/ui";
import { IconAttachment, IconChevronRight, IconClose, IconExport, IconMail } from "../icons";

const PAGE = 200;

/** Gmail system labels get pinned to the top, in this order. */
const SYSTEM_ORDER = [
  "Inbox",
  "Sent",
  "Starred",
  "Important",
  "Drafts",
  "Archived",
  "Spam",
  "Trash",
  "Unread",
  "Opened",
];

interface LabelNode {
  label: LabelInfo | null;
  name: string;
  children: LabelNode[];
  depth: number;
}

function buildTree(labels: LabelInfo[]): { system: LabelInfo[]; user: LabelNode[] } {
  const system: LabelInfo[] = [];
  const user: LabelInfo[] = [];
  for (const l of labels) {
    if (SYSTEM_ORDER.includes(l.name)) system.push(l);
    else user.push(l);
  }
  system.sort((a, b) => SYSTEM_ORDER.indexOf(a.name) - SYSTEM_ORDER.indexOf(b.name));

  // User labels: "Parent/Child" become a tree.
  const roots: LabelNode[] = [];
  const byPath = new Map<string, LabelNode>();
  for (const l of user.sort((a, b) => a.name.localeCompare(b.name))) {
    const parts = l.name.split("/");
    let path = "";
    let parentList = roots;
    let depth = 0;
    for (const part of parts) {
      path = path ? `${path}/${part}` : part;
      let node = byPath.get(path);
      if (!node) {
        node = { label: null, name: part, children: [], depth };
        byPath.set(path, node);
        parentList.push(node);
      }
      parentList = node.children;
      depth += 1;
    }
    byPath.get(l.name)!.label = l;
  }
  return { system, user: roots };
}

export function MailTab() {
  const [labels, setLabels] = useState<LabelInfo[] | null>(null);
  const [selected, setSelected] = useState<LabelInfo | null>(null);
  const [openId, setOpenId] = useState<number | null>(null);

  useEffect(() => {
    mailLabels().then((ls) => {
      setLabels(ls);
      const inbox = ls.find((l) => l.name === "Inbox") ?? ls[0] ?? null;
      setSelected(inbox);
    });
  }, []);

  if (labels === null) {
    return (
      <div className="h-full flex items-center justify-center">
        <Spinner size={26} />
      </div>
    );
  }

  if (labels.length === 0) {
    return (
      <EmptyTab icon={<IconMail size={26} />} title="No mail found">
        This export doesn't contain a Gmail mbox file.
      </EmptyTab>
    );
  }

  const tree = buildTree(labels);

  return (
    <div className="h-full flex min-w-0">
      {/* Label tree */}
      <div className="w-56 shrink-0 border-r border-line/60 overflow-y-auto py-3 px-2">
        {tree.system.map((l) => (
          <LabelButton
            key={l.id}
            label={l}
            depth={0}
            selected={selected?.id === l.id}
            onSelect={() => {
              setSelected(l);
              setOpenId(null);
            }}
          />
        ))}
        {tree.user.length > 0 && (
          <div className="text-[10.5px] uppercase tracking-wider text-ink-faint px-3 pt-4 pb-1">
            Labels
          </div>
        )}
        {tree.user.map((n) => (
          <LabelTreeNode
            key={n.name}
            node={n}
            selectedId={selected?.id ?? null}
            onSelect={(l) => {
              setSelected(l);
              setOpenId(null);
            }}
          />
        ))}
      </div>

      {/* Message list */}
      <MessageList
        key={selected?.id ?? -1}
        label={selected}
        openId={openId}
        onOpen={setOpenId}
      />

      {/* Reader */}
      {openId !== null && <Reader id={openId} />}
    </div>
  );
}

function LabelButton(props: {
  label: LabelInfo;
  depth: number;
  selected: boolean;
  onSelect: () => void;
}) {
  return (
    <button
      onClick={props.onSelect}
      className={`w-full flex items-center gap-2 rounded-lg px-3 py-1.5 text-[13px] transition-colors ${
        props.selected
          ? "bg-clay-soft text-clay-deep font-medium"
          : "text-ink-soft hover:bg-parchment-deep"
      }`}
      style={{ paddingLeft: 12 + props.depth * 14 }}
    >
      <span className="truncate flex-1 text-left">{props.label.name.split("/").pop()}</span>
      <span className="text-[11px] text-ink-faint tabular-nums">
        {props.label.count.toLocaleString()}
      </span>
    </button>
  );
}

function LabelTreeNode(props: {
  node: LabelNode;
  selectedId: number | null;
  onSelect: (l: LabelInfo) => void;
}) {
  const { node } = props;
  const [open, setOpen] = useState(true);
  return (
    <div>
      <div className="flex items-center">
        {node.children.length > 0 && (
          <button
            className="p-0.5 text-ink-faint"
            onClick={() => setOpen((v) => !v)}
            style={{ marginLeft: node.depth * 14 }}
          >
            <IconChevronRight
              size={12}
              className={`transition-transform ${open ? "rotate-90" : ""}`}
            />
          </button>
        )}
        {node.label ? (
          <div className="flex-1 min-w-0">
            <LabelButton
              label={node.label}
              depth={node.children.length > 0 ? 0 : node.depth}
              selected={props.selectedId === node.label.id}
              onSelect={() => props.onSelect(node.label!)}
            />
          </div>
        ) : (
          <div
            className="px-3 py-1.5 text-[13px] text-ink-faint"
            style={{ paddingLeft: 12 + node.depth * 14 }}
          >
            {node.name}
          </div>
        )}
      </div>
      {open &&
        node.children.map((c) => (
          <LabelTreeNode
            key={c.name}
            node={c}
            selectedId={props.selectedId}
            onSelect={props.onSelect}
          />
        ))}
    </div>
  );
}

function MessageList(props: {
  label: LabelInfo | null;
  openId: number | null;
  onOpen: (id: number) => void;
}) {
  const [total, setTotal] = useState<number | null>(null);
  const [rows, setRows] = useState<Map<number, MailRow>>(new Map());
  const pending = useRef(new Set<number>());
  const scrollRef = useRef<HTMLDivElement>(null);

  const labelId = props.label?.id ?? null;

  useEffect(() => {
    mailList(labelId, 0, PAGE).then((r) => {
      setTotal(r.total);
      setRows(new Map(r.rows.map((row, i) => [i, row])));
    });
  }, [labelId]);

  const virt = useVirtualizer({
    count: total ?? 0,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => 64,
    overscan: 12,
  });

  const vItems = virt.getVirtualItems();
  useEffect(() => {
    for (const v of vItems) {
      const page = Math.floor(v.index / PAGE);
      if (pending.current.has(page) || rows.has(page * PAGE)) continue;
      pending.current.add(page);
      mailList(labelId, page * PAGE, PAGE).then((r) => {
        setRows((m) => {
          const next = new Map(m);
          r.rows.forEach((row, i) => next.set(page * PAGE + i, row));
          return next;
        });
      });
    }
  }, [vItems, labelId, rows]);

  return (
    <div
      ref={scrollRef}
      className="w-[24rem] shrink-0 border-r border-line/60 overflow-y-auto"
    >
      {total === null ? (
        <div className="flex justify-center pt-10">
          <Spinner />
        </div>
      ) : total === 0 ? (
        <div className="text-center text-ink-faint text-sm pt-10">No messages</div>
      ) : (
        <div style={{ height: virt.getTotalSize(), position: "relative" }}>
          {vItems.map((v) => {
            const row = rows.get(v.index);
            return (
              <div
                key={v.key}
                style={{
                  position: "absolute",
                  top: 0,
                  left: 0,
                  width: "100%",
                  height: v.size,
                  transform: `translateY(${v.start}px)`,
                }}
              >
                {row ? (
                  <button
                    onClick={() => props.onOpen(row.id)}
                    className={`w-full text-left px-4 py-2 border-b border-line/40 hover:bg-parchment-deep/60 transition-colors ${
                      props.openId === row.id ? "bg-clay-soft/60" : ""
                    }`}
                  >
                    <div className="flex items-baseline justify-between gap-2">
                      <span className="text-[13px] font-medium truncate">
                        {row.fromAddr || "(unknown sender)"}
                      </span>
                      <span className="text-[11px] text-ink-faint whitespace-nowrap tabular-nums">
                        {row.date ? fmtDateTime(row.date) : ""}
                      </span>
                    </div>
                    <div className="text-[12.5px] text-ink-soft truncate">
                      {row.subject || "(no subject)"}
                    </div>
                  </button>
                ) : (
                  <div className="px-4 py-3">
                    <div className="h-3.5 w-2/3 shimmer rounded mb-1.5" />
                    <div className="h-3 w-5/6 shimmer rounded" />
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

function previewable(mime: string): boolean {
  return (
    mime.startsWith("image/") || mime.startsWith("video/") || mime.startsWith("audio/")
  );
}

async function saveAttachmentAs(
  messageId: number,
  index: number,
  suggestedName: string,
): Promise<void> {
  const dest = await save({ defaultPath: suggestedName || "attachment" });
  if (typeof dest === "string") {
    await saveAttachment(messageId, index, dest);
  }
}

function Reader(props: { id: number }) {
  const [msg, setMsg] = useState<MailFull | null>(null);
  const [preview, setPreview] = useState<number | null>(null);

  useEffect(() => {
    setMsg(null);
    setPreview(null);
    mailMessage(props.id).then(setMsg);
  }, [props.id]);

  // Non-previewable types go straight to the save dialog.
  useEffect(() => {
    if (preview === null || !msg) return;
    const a = msg.attachments[preview];
    if (a && !previewable(a.mime)) {
      setPreview(null);
      void saveAttachmentAs(props.id, preview, a.name);
    }
  }, [preview, msg, props.id]);

  const doc = useMemo(() => {
    if (!msg) return null;
    if (msg.bodyHtml) {
      // Belt and braces on top of backend sanitizing: a document-level CSP
      // makes any remote subresource (tracking pixels via srcset/poster/CSS
      // url()) unfetchable, keeping the "nothing leaves your machine" promise.
      const csp =
        '<meta http-equiv="Content-Security-Policy" content="default-src \'none\'; img-src data: cid:; style-src \'unsafe-inline\'">';
      return { kind: "html" as const, value: csp + msg.bodyHtml };
    }
    if (msg.bodyText) return { kind: "text" as const, value: msg.bodyText };
    return null;
  }, [msg]);

  return (
    <div className="flex-1 min-w-0 overflow-y-auto">
      {msg === null ? (
        <div className="flex justify-center pt-10">
          <Spinner />
        </div>
      ) : (
        <div className="px-6 py-5 selectable">
          <h2 className="text-[17px] font-semibold mb-2 leading-snug">
            {msg.subject || "(no subject)"}
          </h2>
          <div className="text-[12.5px] text-ink-soft mb-1">
            <span className="font-medium">{msg.fromAddr}</span>
            {msg.toAddr && <span className="text-ink-faint"> → {msg.toAddr}</span>}
          </div>
          <div className="text-[12px] text-ink-faint mb-3">{fmtDateTime(msg.date)}</div>
          {msg.labels.length > 0 && (
            <div className="flex flex-wrap gap-1.5 mb-4">
              {msg.labels.map((l) => (
                <span
                  key={l}
                  className="bg-parchment-deep text-ink-soft rounded-full px-2.5 py-0.5 text-[11.5px]"
                >
                  {l}
                </span>
              ))}
            </div>
          )}
          {msg.attachments.length > 0 && (
            <div className="mb-4">
              {msg.attachments.map((a, i) => (
                <button
                  key={i}
                  onClick={() => setPreview(i)}
                  title={previewable(a.mime) ? "Click to view" : "Click to save"}
                  className="inline-flex items-center gap-2 text-[12.5px] bg-parchment-deep hover:bg-line rounded-lg px-3 py-1.5 mr-2 mb-1.5 transition-colors cursor-pointer"
                >
                  <IconAttachment size={13} className="text-ink-faint" />
                  {a.name || "attachment"}{" "}
                  <span className="text-ink-faint">({fmtBytes(a.sizeBytes)})</span>
                </button>
              ))}
            </div>
          )}
          <div className="border-t border-line/60 pt-4">
            {doc === null ? (
              <div className="text-ink-faint text-sm">(empty message)</div>
            ) : doc.kind === "html" ? (
              <iframe
                sandbox=""
                srcDoc={doc.value}
                className="w-full min-h-[70vh] bg-white rounded-lg border border-line/60"
                title="message"
              />
            ) : (
              <pre className="whitespace-pre-wrap font-body text-[13.5px] leading-relaxed">
                {doc.value}
              </pre>
            )}
          </div>
          {preview !== null && msg.attachments[preview] && (
            <AttachmentPreview
              messageId={props.id}
              index={preview}
              name={msg.attachments[preview].name}
              mime={msg.attachments[preview].mime}
              onNav={(delta) => {
                // Step to the next/previous previewable attachment.
                let j = preview + delta;
                while (j >= 0 && j < msg.attachments.length) {
                  if (previewable(msg.attachments[j].mime)) {
                    setPreview(j);
                    return;
                  }
                  j += delta;
                }
              }}
              onClose={() => setPreview(null)}
            />
          )}
        </div>
      )}
    </div>
  );
}

function AttachmentPreview(props: {
  messageId: number;
  index: number;
  name: string;
  mime: string;
  onNav: (delta: number) => void;
  onClose: () => void;
}) {
  const url = mailAttachmentUrl(props.messageId, props.index);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") props.onClose();
      if (e.key === "ArrowLeft") props.onNav(-1);
      if (e.key === "ArrowRight") props.onNav(1);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [props]);

  return (
    <div
      className="fixed inset-0 z-50 bg-ink/90 flex flex-col items-center justify-center p-8"
      onClick={props.onClose}
    >
      <div className="absolute top-4 left-4 right-4 flex items-center gap-3 text-white/80 z-10">
        <span className="text-[13px] truncate">{props.name}</span>
        <div className="flex-1" />
        <button
          className="inline-flex items-center gap-1.5 text-[13px] hover:text-white bg-white/10 rounded-lg px-3 py-1.5"
          onClick={(e) => {
            e.stopPropagation();
            void saveAttachmentAs(props.messageId, props.index, props.name);
          }}
        >
          <IconExport size={14} />
          Save…
        </button>
        <button className="hover:text-white p-1" onClick={props.onClose}>
          <IconClose size={20} />
        </button>
      </div>
      <div
        className="max-w-full max-h-full flex items-center justify-center"
        onClick={(e) => e.stopPropagation()}
      >
        {props.mime.startsWith("image/") ? (
          <img src={url} className="max-h-[85vh] max-w-full object-contain" alt={props.name} />
        ) : props.mime.startsWith("video/") ? (
          <video src={url} controls autoPlay className="max-h-[85vh] max-w-full" />
        ) : (
          <audio src={url} controls className="w-96" />
        )}
      </div>
    </div>
  );
}
