import { useEffect, useMemo, useState } from "react";
import { contactPhotoUrl, contactsList } from "../ipc";
import type { ContactRow } from "../types";
import { EmptyTab, Spinner } from "../components/ui";
import { IconContacts, IconSearch } from "../icons";

export function ContactsTab() {
  const [contacts, setContacts] = useState<ContactRow[] | null>(null);
  const [search, setSearch] = useState("");
  const [selected, setSelected] = useState<ContactRow | null>(null);

  useEffect(() => {
    contactsList("").then(setContacts);
  }, []);

  const filtered = useMemo(() => {
    if (!contacts) return [];
    const q = search.trim().toLowerCase();
    if (!q) return contacts;
    return contacts.filter(
      (c) =>
        c.displayName.toLowerCase().includes(q) ||
        c.emails.some((e) => e.toLowerCase().includes(q)) ||
        c.phones.some((p) => p.includes(q)),
    );
  }, [contacts, search]);

  const groups = useMemo(() => {
    const m = new Map<string, ContactRow[]>();
    for (const c of filtered) {
      const g = c.groupName || "All Contacts";
      if (!m.has(g)) m.set(g, []);
      m.get(g)!.push(c);
    }
    return [...m.entries()].sort((a, b) =>
      a[0] === "All Contacts" ? -1 : b[0] === "All Contacts" ? 1 : a[0].localeCompare(b[0]),
    );
  }, [filtered]);

  if (contacts === null) {
    return (
      <div className="h-full flex items-center justify-center">
        <Spinner size={26} />
      </div>
    );
  }

  if (contacts.length === 0) {
    return (
      <EmptyTab icon={<IconContacts size={26} />} title="No contacts found">
        This export doesn't include a Contacts folder. Contacts appear here when the
        export was made with Contacts selected at takeout.google.com.
      </EmptyTab>
    );
  }

  return (
    <div className="h-full flex">
      <div className="flex-1 min-w-0 overflow-y-auto">
        <div className="max-w-3xl mx-auto px-8 py-6">
          <div className="relative mb-6">
            <IconSearch
              size={16}
              className="absolute left-3.5 top-1/2 -translate-y-1/2 text-ink-faint"
            />
            <input
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="Search contacts…"
              className="w-full bg-card border border-line rounded-xl pl-10 pr-4 py-2.5 text-sm outline-none focus:border-clay selectable"
            />
          </div>
          {groups.map(([group, rows]) => (
            <div key={group} className="mb-6">
              <div className="text-[11px] uppercase tracking-wider text-ink-faint mb-2">
                {group} · {rows.length}
              </div>
              <div className="bg-card rounded-2xl shadow-card border border-line/60 divide-y divide-line/40">
                {rows.map((c) => (
                  <button
                    key={c.id}
                    onClick={() => setSelected(c)}
                    className={`w-full flex items-center gap-3 px-4 py-2.5 text-left hover:bg-parchment-deep/50 first:rounded-t-2xl last:rounded-b-2xl ${
                      selected?.id === c.id ? "bg-clay-soft/50" : ""
                    }`}
                  >
                    <Avatar contact={c} />
                    <div className="min-w-0">
                      <div className="text-[13.5px] font-medium truncate">
                        {c.displayName || "(no name)"}
                      </div>
                      <div className="text-[12px] text-ink-faint truncate">
                        {c.emails[0] ?? c.phones[0] ?? ""}
                      </div>
                    </div>
                  </button>
                ))}
              </div>
            </div>
          ))}
        </div>
      </div>

      {selected && (
        <aside className="w-80 shrink-0 border-l border-line/60 overflow-y-auto p-6 selectable">
          <div className="flex flex-col items-center text-center mb-5">
            <Avatar contact={selected} size={72} />
            <h2 className="text-lg font-semibold mt-3">{selected.displayName}</h2>
            {selected.orgs.length > 0 && (
              <div className="text-[12.5px] text-ink-soft">{selected.orgs.join(" · ")}</div>
            )}
          </div>
          {selected.emails.length > 0 && (
            <DetailBlock label="Email">
              {selected.emails.map((e) => (
                <div key={e} className="break-all">
                  {e}
                </div>
              ))}
            </DetailBlock>
          )}
          {selected.phones.length > 0 && (
            <DetailBlock label="Phone">
              {selected.phones.map((p) => (
                <div key={p}>{p}</div>
              ))}
            </DetailBlock>
          )}
          <DetailBlock label="Group">{selected.groupName || "All Contacts"}</DetailBlock>
        </aside>
      )}
    </div>
  );
}

function Avatar(props: { contact: ContactRow; size?: number }) {
  const s = props.size ?? 36;
  const initials = props.contact.displayName
    .split(/\s+/)
    .map((w) => w[0])
    .filter(Boolean)
    .slice(0, 2)
    .join("")
    .toUpperCase();
  if (props.contact.hasPhoto) {
    return (
      <img
        src={contactPhotoUrl(props.contact.id)}
        width={s}
        height={s}
        className="rounded-full object-cover shrink-0"
        style={{ width: s, height: s }}
        alt=""
      />
    );
  }
  return (
    <div
      className="rounded-full bg-sage-soft text-sage flex items-center justify-center font-semibold shrink-0"
      style={{ width: s, height: s, fontSize: s * 0.36 }}
    >
      {initials || "?"}
    </div>
  );
}

function DetailBlock(props: { label: string; children: React.ReactNode }) {
  return (
    <div className="mb-4">
      <div className="text-[11px] uppercase tracking-wider text-ink-faint mb-1">
        {props.label}
      </div>
      <div className="text-[13.5px] space-y-1">{props.children}</div>
    </div>
  );
}
