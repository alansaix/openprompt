// Quill editor for one project note. Auto-saves; flushes on unmount.

import * as React from 'react';
import Quill from 'quill';
import 'quill/dist/quill.snow.css';
import { PlusIcon, StickyNoteIcon } from 'lucide-react';
import { toast } from 'sonner';

import { Button } from '@/components/ui/button';
import {
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from '@/components/ui/empty';
import { getNote, saveNote } from '@/store';

const EMPTY_DELTA = '{"ops":[{"insert":"\\n"}]}';

const TOOLBAR = [
  [{ header: [1, 2, false] }],
  ['bold', 'italic', 'underline'],
  [{ list: 'ordered' }, { list: 'bullet' }, { list: 'check' }],
  ['link'],
];

type Op = { insert?: string | unknown; attributes?: Record<string, unknown> };

export function deltaToMarkdown(delta: { ops?: Op[] }): string {
  const lines: string[] = [];
  let buf = '';
  for (const op of delta.ops ?? []) {
    if (typeof op.insert !== 'string') continue;
    const parts = op.insert.split('\n');
    for (let i = 0; i < parts.length; i++) {
      buf += parts[i];
      if (i < parts.length - 1) {
        lines.push(formatLine(buf, op.attributes));
        buf = '';
      }
    }
  }
  if (buf) lines.push(formatLine(buf, undefined));
  return lines.join('\n').trim();
}

function formatLine(text: string, attrs?: Record<string, unknown>): string {
  const header = attrs?.header;
  if (header === 1) return `# ${text}`;
  if (header === 2) return `## ${text}`;
  const list = attrs?.list;
  if (list === 'bullet') return `- ${text}`;
  if (list === 'ordered') return `1. ${text}`;
  if (list === 'checked') return `- [x] ${text}`;
  if (list === 'unchecked' || list === 'check') return `- [ ] ${text}`;
  return text;
}

function EmptyNote({ onCreate }: { onCreate: () => void }) {
  return (
    <div className="flex flex-1 items-center justify-center p-12">
      <Empty className="border-0">
        <EmptyHeader>
          <EmptyMedia variant="icon">
            <StickyNoteIcon />
          </EmptyMedia>
          <EmptyTitle>No note selected</EmptyTitle>
          <EmptyDescription>Create a note for todos or project context.</EmptyDescription>
        </EmptyHeader>
        <Button variant="outline" size="sm" className="mt-2" onClick={onCreate}>
          <PlusIcon className="size-3.5" />
          New note
        </Button>
      </Empty>
    </div>
  );
}

/** Snow theme inserts the toolbar as a sibling; strip leftovers React does not own. */
function stripQuillChrome(parent: HTMLElement | null, editor: HTMLElement) {
  if (!parent) return;
  for (const node of [...parent.children]) {
    if (node === editor) continue;
    if (
      node.classList.contains('ql-toolbar') ||
      node.classList.contains('ql-tooltip') ||
      node.classList.contains('ql-clipboard')
    ) {
      node.remove();
    }
  }
}

type Props = {
  noteId: string | null;
  title: string;
  onTitle: (t: string) => void;
  onCreate: () => void;
  onMissing: () => void;
  onSaved: () => void;
};

export function NoteEditor({ noteId, title, onTitle, onCreate, onMissing, onSaved }: Props) {
  const host = React.useRef<HTMLDivElement>(null);
  const quillRef = React.useRef<Quill | null>(null);
  const pending = React.useRef<{ id: string; title: string; delta: string; text: string } | null>(
    null
  );
  const timer = React.useRef<ReturnType<typeof setTimeout> | null>(null);
  const loadedIdRef = React.useRef<string | null>(null);
  const titleRef = React.useRef(title);
  titleRef.current = title;
  const onTitleRef = React.useRef(onTitle);
  onTitleRef.current = onTitle;
  const onSavedRef = React.useRef(onSaved);
  onSavedRef.current = onSaved;
  const onMissingRef = React.useRef(onMissing);
  onMissingRef.current = onMissing;

  const flush = React.useCallback(async () => {
    const p = pending.current;
    if (!p) return;
    pending.current = null;
    try {
      await saveNote(p.id, p.title, p.delta, p.text);
      onSavedRef.current();
    } catch (e) {
      pending.current = p;
      toast.error(String(e));
    }
  }, []);

  const schedule = React.useCallback(
    (id: string, nextTitle: string, delta: string, text: string) => {
      pending.current = { id, title: nextTitle, delta, text };
      if (timer.current) clearTimeout(timer.current);
      timer.current = setTimeout(() => {
        timer.current = null;
        void flush();
      }, 500);
    },
    [flush]
  );

  React.useEffect(() => {
    const el = host.current;
    if (!noteId || !el) return;
    const parent = el.parentElement;
    const baseClass = el.className;
    const q = new Quill(el, {
      theme: 'snow',
      placeholder: 'Write a note…',
      modules: { toolbar: TOOLBAR },
    });
    quillRef.current = q;
    const onChange = (_d: unknown, _o: unknown, source: string) => {
      if (source !== 'user') return;
      const id = loadedIdRef.current;
      if (!id) return;
      const contents = q.getContents();
      schedule(id, titleRef.current, JSON.stringify(contents), deltaToMarkdown(contents));
    };
    q.on('text-change', onChange);
    return () => {
      q.off('text-change', onChange);
      if (timer.current) {
        clearTimeout(timer.current);
        timer.current = null;
      }
      void flush();
      quillRef.current = null;
      stripQuillChrome(parent, el);
      el.replaceChildren();
      el.className = baseClass;
    };
  }, [noteId, schedule, flush]);

  React.useEffect(() => {
    if (!noteId) {
      loadedIdRef.current = null;
      onTitleRef.current('');
      return;
    }
    loadedIdRef.current = null;
    let alive = true;
    void getNote(noteId)
      .then(n => {
        if (!alive) return;
        const q = quillRef.current;
        if (!q) return;
        loadedIdRef.current = n.id;
        onTitleRef.current(n.title);
        try {
          q.setContents(JSON.parse(n.delta || EMPTY_DELTA), 'api');
        } catch {
          q.setContents(JSON.parse(EMPTY_DELTA), 'api');
        }
      })
      .catch(() => {
        if (!alive) return;
        toast.error('Note not found');
        onMissingRef.current();
      });
    return () => {
      alive = false;
    };
  }, [noteId]);

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {noteId ? (
        <div className="note-editor flex min-h-0 flex-1 flex-col">
          <div ref={host} className="flex min-h-0 flex-1 flex-col" />
        </div>
      ) : (
        <EmptyNote onCreate={onCreate} />
      )}
    </div>
  );
}
