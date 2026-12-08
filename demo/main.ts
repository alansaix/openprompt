// The hosted demo's entry (vite.demo.config.ts): the real app, with Tauri's own
// IPC mock answering every command from a data.json placed beside the build.
// Read-only: what changes nothing is answered from it, a command that would
// change something answers as if it had, and any not listed gets the store back.
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';

type Args = Record<string, unknown>;
/** One batch as `pit_show` answers it: only what the mock reads of it. */
type Shown = {
  commitList?: { id: string; prompts: number }[];
  promptList?: { text: string; commit: string | null }[];
};
type Data = {
  viewer: string;
  store: { projects: { id: string; prompts: { id: string; favorite?: boolean }[] }[] };
  changes: Record<string, unknown>;
  usage: Record<string, unknown>;
  pit: Record<string, unknown>;
  pitShow: Record<string, Shown | undefined>;
  git: Record<
    string,
    {
      info: unknown;
      log: unknown[];
      branches: unknown;
      diffs: Record<string, unknown>;
      commitDiffs: Record<string, unknown>;
    }
  >;
  gitProject: Record<string, unknown>;
  monitoring: Record<string, unknown>;
};

const data: Data = await fetch('./data.json').then(r => r.json());
const now = Date.now();
const permissions = {
  granted: Object.fromEntries([
    ['ide', { grantedAt: now }],
    ...data.store.projects.map(p => [`project:${p.id}`, { grantedAt: now }]),
  ]),
};
const emptyDiff = (path: unknown) => ({ path: String(path), before: '', after: '' });
const enhance = { available: true, busy: false, draft: '', source: '', outcome: '' };
let revision = 0;
/** The prompts of a batch that are in no commit yet. */
const waitingIn = (args: Args) =>
  (data.pitShow[`${args.projectId}:${args.batchId ?? 'main'}`]?.promptList ?? []).filter(
    p => !p.commit
  );
const count = (ids: unknown) => (Array.isArray(ids) ? ids.length : 0);

function answer(cmd: string, args: Args = {}): unknown {
  const repo = data.git[String(args.folder ?? '')];
  const project = data.store.projects.find(p => p.id === args.projectId);
  switch (cmd) {
    case 'platform':
      return 'macos';
    case 'ax_trusted':
      return true;
    case 'get_store':
      return data.store;
    case 'store_revision':
      return String(revision);
    case 'get_prompts':
      return [];
    case 'get_changes':
      return data.changes[String(args.promptId)] ?? [];
    case 'get_usage':
      return data.usage[String(args.projectId)];
    case 'pit_status':
      return data.pit[String(args.projectId)];
    case 'pit_show':
      return data.pitShow[`${args.projectId}:${args.batchId ?? 'main'}`];
    case 'pit_suggest_commit': {
      // No model here: the first prompt waiting stands in for its answer, and
      // `api` keeps the app from saying it fell back to the prompts.
      const waiting = waitingIn(args);
      const first = waiting.at(-1)?.text.split('\n')[0] ?? '';
      return { message: first.slice(0, 72), prompts: waiting.length, source: 'api' };
    }
    case 'pit_commit':
      return { commit: 'demo', prompts: waitingIn(args).length };
    case 'pit_undo_commit':
      // How many prompts the commit held: they are in no commit again.
      return (
        Object.values(data.pitShow)
          .flatMap(s => s?.commitList ?? [])
          .find(c => c.id === args.commitId)?.prompts ?? 0
      );
    case 'pit_create_batch':
      return { batch: 'demo', prompts: 0 };
    case 'pit_checkout':
      return null;
    case 'pit_move_to_batch':
    case 'pit_move_prompts':
      return count(args.ids);
    case 'pit_delete_batch':
      return 0;
    case 'revert_prompt':
    case 'revert_change':
      return { reverted: [], skipped: [] };
    case 'git_project':
      return data.gitProject[String(args.projectId)];
    case 'git_info':
      return repo?.info ?? { folder: args.folder, isRepo: false, changed: 0, files: [] };
    case 'git_log':
      return repo?.log ?? [];
    case 'git_branches':
      return repo?.branches ?? { local: [], remote: [] };
    case 'git_file_diff':
      return repo?.diffs[String(args.path)] ?? emptyDiff(args.path);
    case 'git_commit_file_diff':
      return repo?.commitDiffs[`${args.commit}:${args.path}`] ?? emptyDiff(args.path);
    case 'git_compare':
      return { base: args.base, head: args.head, ahead: 0, behind: 0, commits: [] };
    case 'suggest_commit': {
      // No model here: a message from the names of the files picked.
      const paths = Array.isArray(args.paths) ? args.paths.map(String) : [];
      const name = paths[0]?.split('/').pop() ?? '';
      return {
        summary: paths.length === 1 ? `Update ${name}` : `Update ${paths.length} files`,
        description: '',
        prompts: 0,
        source: 'api',
      };
    }
    case 'git_repository_options':
      return {
        gitignore: [],
        licenses: [],
        defaultPath: `/Users/${data.viewer.toLowerCase()}/Documents`,
      };
    case 'monitored_tools':
      return data.monitoring[String(args.projectId ?? '')] ?? data.monitoring[''];
    case 'permission_status':
      return permissions;
    case 'detect_ides':
      return {};
    case 'tool_labels':
      return { cursor: 'Cursor' };
    case 'pithub_status':
      return {
        url: 'https://openprompt.tech',
        connected: true,
        email: `${data.viewer.toLowerCase()}@example.com`,
        lastSyncAt: now,
        lastError: null,
        parts: 0,
        syncing: false,
      };
    case 'pithub_account':
      return { projects: [], github: true };
    case 'report_bug':
      return null;
    case 'github_status':
      return {
        connected: true,
        login: data.viewer.toLowerCase(),
        name: data.viewer,
        method: 'oauth',
      };
    case 'enhance_status':
      return enhance;
    case 'ide_index_status':
      return { on: true, ides: [], problem: null, failed: [] };
    case 'editors':
      return [
        { id: 'cursor', label: 'Cursor' },
        { id: 'vscode', label: 'VS Code' },
      ];
    case 'my_teams':
      // No teams and no invitations. The plan is part of the answer's shape: it names no price.
      return {
        teams: [],
        invites: [],
        plan: { price: 0, members: 0, extraMember: 0, yearlyPrice: 0, yearlyExtraMember: 0 },
      };
    case 'get_context':
      return {
        enabled: true,
        indexOn: true,
        promptCount: project?.prompts.length ?? 0,
        changeFileCount: 0,
        paths: [],
        fileCount: 0,
      };
    case 'index_details':
      return {
        repos: [],
        cap: 4000,
        maxFileKb: 256,
        roots: [],
        outside: { files: 0, chars: 0, sample: [] },
        saved: { prompts: { files: 0, chars: 0 } },
        unplacedPrompts: 0,
        total: { files: 0, chars: 0, chunks: 0 },
      };
    case 'notch_state':
      return {
        cells: [],
        sessions: [],
        config: {
          visible: true,
          y: 0.5,
          size: 'medium',
          edge: 'right',
          agents: [],
          snoozedUntil: 0,
        },
        roster: [],
        enhance,
        monitoring: true,
        platform: 'macos',
        batch: null,
      };
    case 'notch_set_config':
      return args.config;
    case 'plugin:app|version':
      return '1.0.7';
    case 'plugin:app|name':
      return 'OpenPrompt';
    case 'plugin:updater|check':
      return null;
    case 'plugin:window|is_visible':
      return true;
    case 'plugin:window|is_minimized':
      return false;
    case 'set_favorite':
      for (const p of data.store.projects.flatMap(x => x.prompts)) {
        if (p.id === args.id) p.favorite = !!args.favorite;
      }
      revision++;
      return data.store;
  }
  return data.store;
}

mockWindows('main');
mockIPC((cmd, args) => answer(cmd, args as Args), { shouldMockEvents: true });

// Follow the site's light or dark theme while it is shown in an iframe.
try {
  const site = window.parent !== window ? window.parent.document.documentElement : null;
  if (site) {
    const follow = () => {
      const theme = site.classList.contains('dark') ? 'dark' : 'light';
      localStorage.setItem('theme', theme);
      window.dispatchEvent(new StorageEvent('storage', { key: 'theme', newValue: theme }));
    };
    follow();
    new MutationObserver(follow).observe(site, { attributes: true, attributeFilter: ['class'] });
  }
} catch {
  // another origin's page: keep the app's own theme
}

await import('../src/main');
