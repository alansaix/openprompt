import { useEffect, useRef, useState } from 'react';
import {
  BookMarkedIcon,
  InfinityIcon,
  PlusIcon,
  SquarePenIcon,
  TargetIcon,
  Trash2Icon,
} from 'lucide-react';
import { toast } from 'sonner';

import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { SwitchToggle } from '@/components/ui/switch';
import { Textarea } from '@/components/ui/textarea';
import { useConfirm } from '@/components/confirm-dialog';
import {
  SettingsChoiceTile,
  SettingsSection,
  SourceLogo,
  settingsBodyTextClass,
  settingsChoiceRowClass,
  settingsFieldLabelClass,
} from '@/components/workspace/shared';
import { fmtInt } from '@/lib/usage';
import { cn } from '@/lib/utils';
import {
  MAX_SKILLS,
  MAX_SKILL_DESCRIPTION,
  MAX_SKILL_INSTRUCTIONS,
  MAX_SKILL_NAME,
  deleteSkill,
  getSkills,
  ideIndexStatus,
  saveSkill,
  skillSlug,
  type IdeIndexRow,
  type Project,
  type Skill,
  type SkillDraft,
} from '@/store';

const EMPTY_DRAFT: SkillDraft = { name: '', description: '', instructions: '', always: false };

/** The capture source whose logo stands for an IDE the index is registered in. */
const logoFor = (ide: string) => (ide === 'antigravity-cli' ? 'antigravity' : ide);

/**
 * Project settings → Skills: instructions written once for the project and
 * followed by every agent tool connected to OpenPrompt (see skills.rs). They
 * reach agents through the MCP server, never as files in the repo.
 */
export function ProjectSkills({
  project,
  onChange,
}: {
  project: Project;
  /** Every skill of the project, each time the list loads or changes. */
  onChange?: (skills: Skill[]) => void;
}) {
  const [skills, setSkills] = useState<Skill[] | null>(null);
  const [draft, setDraft] = useState<SkillDraft | null>(null);
  const [saving, setSaving] = useState(false);
  const [confirmDialog, confirm] = useConfirm();
  const editorRef = useRef<HTMLDivElement>(null);
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;
  useEffect(() => {
    if (skills) onChangeRef.current?.(skills);
  }, [skills]);

  useEffect(() => {
    let live = true;
    setSkills(null);
    setDraft(null);
    getSkills(project.id)
      .then(s => live && setSkills(s))
      .catch(e => {
        if (!live) return;
        setSkills([]);
        toast.error(String(e));
      });
    return () => {
      live = false;
    };
  }, [project.id]);

  // The agent tools these skills reach: the ones OpenPrompt's MCP server is
  // registered in. When sharing is off or one is missing, IdeIndexNotice
  // above the page already says so.
  const [tools, setTools] = useState<IdeIndexRow[] | null>(null);
  useEffect(() => {
    let live = true;
    ideIndexStatus()
      .then(s => live && setTools(s.on ? s.ides.filter(i => i.registered) : []))
      .catch(() => live && setTools([]));
    return () => {
      live = false;
    };
  }, []);

  useEffect(() => {
    // when the editor opens, not on every keystroke
    if (draft) editorRef.current?.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
  }, [draft === null, draft?.id]);

  const list = skills ?? [];
  const full = list.length >= MAX_SKILLS;
  const slug = draft ? skillSlug(draft.name) : '';
  const clash = draft ? list.some(s => s.name === slug && s.id !== draft.id) : false;
  /** The saved name of the skill being edited, not the one being typed. */
  const editingName = draft?.id ? list.find(s => s.id === draft.id)?.name : undefined;
  const problem = !draft
    ? null
    : !slug
      ? 'Give it a name.'
      : slug.length > MAX_SKILL_NAME
        ? `Names are at most ${MAX_SKILL_NAME} characters.`
        : clash
          ? `This project already has a skill named “${slug}”.`
          : !draft.description.trim()
            ? 'Say what it is for: agents decide when to apply it from this.'
            : !draft.instructions.trim()
              ? 'Write the instructions.'
              : null;

  const save = async () => {
    if (!draft || problem || saving) return;
    setSaving(true);
    try {
      setSkills(await saveSkill(project.id, draft));
      toast(draft.id ? `Saved ${slug}` : `Added ${slug}`, {
        description: 'Agents in this project get it on their next request.',
      });
      setDraft(null);
    } catch (e) {
      toast.error(String(e));
    } finally {
      setSaving(false);
    }
  };

  const setEnabled = async (skill: Skill, enabled: boolean) => {
    setSkills(prev => prev?.map(s => (s.id === skill.id ? { ...s, enabled } : s)) ?? prev);
    try {
      setSkills(await saveSkill(project.id, { ...skill, enabled }));
    } catch (e) {
      toast.error(String(e));
      setSkills(await getSkills(project.id).catch(() => skills));
    }
  };

  const remove = (skill: Skill) =>
    confirm({
      title: `Delete “${skill.name}”?`,
      description:
        'Agents in this project stop getting it. To keep it without agents using it, switch it off instead. This cannot be undone.',
      action: 'Delete skill',
      onConfirm: () =>
        void deleteSkill(project.id, skill.id)
          .then(next => {
            setSkills(next);
            if (draft?.id === skill.id) setDraft(null);
            toast(`Deleted ${skill.name}`);
          })
          .catch(e => toast.error(String(e))),
    });

  const editor = draft && (
    <div ref={editorRef}>
      <SettingsSection
        title={editingName ? `Edit ${editingName}` : 'New skill'}
        description="Write it the way you would brief a new teammate: what to do, in what order, and what to avoid."
      >
        <form
          className="space-y-5"
          onSubmit={e => {
            e.preventDefault();
            void save();
          }}
          onKeyDown={e => {
            if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
              e.preventDefault();
              void save();
            }
            if (e.key === 'Escape' && !saving) setDraft(null);
          }}
        >
          <div className="space-y-1.5">
            <label htmlFor="skill-name" className={settingsFieldLabelClass}>
              Name
            </label>
            <Input
              id="skill-name"
              autoFocus
              value={draft.name}
              maxLength={MAX_SKILL_NAME + 16}
              placeholder="api-conventions"
              aria-invalid={!!draft.name && (!slug || clash || slug.length > MAX_SKILL_NAME)}
              onChange={e => setDraft({ ...draft, name: e.target.value })}
            />
            <p className="text-xs text-muted-foreground">
              {slug ? (
                <>
                  Agents call it <code className="font-mono text-foreground">{slug}</code>.
                </>
              ) : (
                'Letters a–z, digits and hyphens.'
              )}
            </p>
          </div>

          <div className="space-y-1.5">
            <label htmlFor="skill-description" className={settingsFieldLabelClass}>
              When to use it
            </label>
            <Input
              id="skill-description"
              value={draft.description}
              maxLength={MAX_SKILL_DESCRIPTION}
              placeholder="Adding or changing an API route, a handler or its tests."
              onChange={e => setDraft({ ...draft, description: e.target.value })}
            />
            <p className="text-xs text-muted-foreground">
              Agents read this to decide whether a task needs the skill.
            </p>
          </div>

          <div className="space-y-2">
            <p className={settingsFieldLabelClass}>Apply</p>
            <div className={cn(settingsChoiceRowClass, 'sm:grid-cols-2')}>
              <SettingsChoiceTile
                active={!draft.always}
                icon={<TargetIcon className="size-4" />}
                title="When the task matches"
                description="Agents see its name and description, and read it when a task calls for it."
                onClick={() => setDraft({ ...draft, always: false })}
              />
              <SettingsChoiceTile
                active={!!draft.always}
                icon={<InfinityIcon className="size-4" />}
                title="On every task"
                description="Sent whole at the start of every task. Keep these short."
                onClick={() => setDraft({ ...draft, always: true })}
              />
            </div>
          </div>

          <div className="space-y-1.5">
            <div className="flex items-baseline justify-between gap-2">
              <label htmlFor="skill-instructions" className={settingsFieldLabelClass}>
                Instructions
              </label>
              <span className="text-xs tabular-nums text-muted-foreground">
                {fmtInt(draft.instructions.length)} / {fmtInt(MAX_SKILL_INSTRUCTIONS)}
              </span>
            </div>
            <Textarea
              id="skill-instructions"
              rows={12}
              value={draft.instructions}
              maxLength={MAX_SKILL_INSTRUCTIONS}
              className="font-mono text-[13px] leading-relaxed placeholder:text-muted-foreground/60 md:text-[13px]"
              placeholder={
                '- Routes live in server/routes, one file per resource.\n- Validate input with zod before touching the database.\n- Add a test in server/routes/__tests__ for every new route.'
              }
              onChange={e => setDraft({ ...draft, instructions: e.target.value })}
            />
            <p className="text-xs text-muted-foreground">Markdown works.</p>
          </div>

          <div className="flex items-center justify-end gap-2">
            {problem && (draft.name || draft.description || draft.instructions) ? (
              <p className="mr-auto text-xs text-muted-foreground">{problem}</p>
            ) : null}
            <Button type="button" variant="ghost" disabled={saving} onClick={() => setDraft(null)}>
              Cancel
            </Button>
            <Button type="submit" disabled={!!problem || saving}>
              {saving ? 'Saving…' : draft.id ? 'Save skill' : 'Add skill'}
            </Button>
          </div>
        </form>
      </SettingsSection>
    </div>
  );

  return (
    <>
      {confirmDialog}
      {editor}
      <SettingsSection
        title="Saved skills"
        description="Written once here and read by each agent tool through OpenPrompt. Nothing goes into your repositories."
        action={
          <Button
            size="sm"
            disabled={skills === null || full || !!draft}
            title={full ? `A project can have at most ${MAX_SKILLS} skills` : 'Add a skill'}
            onClick={() => setDraft({ ...EMPTY_DRAFT })}
          >
            <PlusIcon />
            New skill
          </Button>
        }
        flush={list.length > 0}
      >
        {skills === null ? (
          <p className={settingsBodyTextClass}>Loading…</p>
        ) : list.length === 0 ? (
          <div className="flex flex-col items-center gap-2 py-6 text-center">
            <BookMarkedIcon className="size-6 text-muted-foreground" />
            <p className="text-sm font-medium">No skills yet</p>
            <p className={cn(settingsBodyTextClass, 'max-w-md')}>
              Add your conventions, checklists and how-tos - a release process, how to write
              migrations, the review checklist. Claude Code, Cursor, Codex and the rest apply the
              same ones here.
            </p>
          </div>
        ) : (
          list.map(s => (
            <div key={s.id} className="flex items-start gap-3 px-4 py-3">
              <div className={cn('min-w-0 flex-1', !s.enabled && 'opacity-60')}>
                <div className="flex flex-wrap items-center gap-2">
                  <code className="truncate font-mono text-sm">{s.name}</code>
                  <Badge variant="outline" className="h-5 gap-1 text-xs font-normal">
                    {s.always ? (
                      <InfinityIcon className="size-3" />
                    ) : (
                      <TargetIcon className="size-3" />
                    )}
                    {s.always ? 'Every task' : 'When it matches'}
                  </Badge>
                  {!s.enabled && (
                    <Badge variant="secondary" className="h-5 text-xs font-normal">
                      Off
                    </Badge>
                  )}
                </div>
                <p className="mt-0.5 line-clamp-2 text-sm leading-relaxed text-muted-foreground">
                  {s.description}
                </p>
              </div>
              <div className="flex shrink-0 items-center gap-1">
                <SwitchToggle
                  id={`skill-on-${s.id}`}
                  checked={s.enabled}
                  label={`Agents use ${s.name}`}
                  onCheckedChange={v => void setEnabled(s, v)}
                />
                <Button
                  size="icon-sm"
                  variant="ghost"
                  title="Edit"
                  disabled={!!draft && draft.id !== s.id}
                  onClick={() =>
                    setDraft({
                      id: s.id,
                      name: s.name,
                      description: s.description,
                      instructions: s.instructions,
                      always: s.always,
                    })
                  }
                >
                  <SquarePenIcon />
                  <span className="sr-only">Edit {s.name}</span>
                </Button>
                <Button size="icon-sm" variant="ghost" title="Delete" onClick={() => remove(s)}>
                  <Trash2Icon />
                  <span className="sr-only">Delete {s.name}</span>
                </Button>
              </div>
            </div>
          ))
        )}
      </SettingsSection>

      <SettingsSection
        title="How agents use them"
        description={
          <>
            At the start of a task an agent gets this project’s <em>every task</em> skills in full
            and the others by name and description, and reads one of those with the{' '}
            <code className="font-mono">project_skill</code> tool when its task matches. Claude Code
            also offers each skill as a slash command,{' '}
            <code className="font-mono">/mcp__openprompt__&lt;name&gt;</code>. Edits reach open
            chats without a restart.
          </>
        }
      >
        {tools === null ? null : tools.length === 0 ? (
          <p className={settingsBodyTextClass}>
            No agent tool on this machine is connected to OpenPrompt yet, so none gets these skills.
          </p>
        ) : (
          <div className="space-y-2">
            <p className={settingsFieldLabelClass}>Applied by</p>
            <ul className="flex flex-wrap gap-2">
              {tools.map(t => (
                <li
                  key={t.id}
                  className="flex items-center gap-1.5 rounded-md border px-2 py-1 text-sm"
                >
                  <SourceLogo source={logoFor(t.id)} className="size-4" />
                  {t.label}
                </li>
              ))}
            </ul>
          </div>
        )}
      </SettingsSection>
    </>
  );
}
