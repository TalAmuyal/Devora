/** How long a settings action may take to land its write: inside the step's own timeout (30 s), so that a write that
 * never settles fails saying so, rather than as a bare step timeout. */
const SETTINGS_SETTLE_MS = 20_000;

/** A client for the app's test bridge (`Sources/AppShell/TestBridge.swift`). */

export interface AgentInbox {
  subscriptions: { id: number; subject: string; watches: string; health: string; status: string }[];
  queued: { subject: string; line: string }[];
}

export interface AgentChatState {
  /** The inbox widget's label and what it says needs attention; null while it's hidden. */
  inboxWidget: { label: string; attention: string | null } | null;
  /** Who the agent acts as on GitHub, in a line, as the More menu says it. */
  githubIdentity: string;
  globallyPaused: boolean;
  globallyHeld: boolean;
  pauseWidget: { label: string; tooltip: string; enabled: boolean; keepPaused: boolean; keptPaused: boolean };
  /** The Plan widget and its popover; null while hidden. */
  planWidget: {
    text: string;
    tint: 'normal' | 'near' | 'limited';
    subscription: string | null;
    windows: { label: string; percent: number | null }[];
    overage: string | null;
    note: string | null;
    spend: { agentToday: string; agentMonth: string; agentsToday: string; agentsMonth: string; basis: string } | null;
  } | null;
  modelWidget: { label: string; grayed: boolean; mismatch: boolean; tooltip: string; glyphTooltip: string | null };
  context: {
    used: string;
    window: string;
    threshold: number;
    defaultThreshold: number;
    compaction: 'idle' | 'requested' | 'underway';
  } | null;
  /** What the Context widget's popover shows. */
  contextPopover: {
    compactTitle: string;
    compactEnabled: boolean;
    compactsAt: string;
    thresholdEnabled: boolean;
    thresholdNote: string;
  };
  dom: {
    text: string;
    rows: { sequence: string; kind: string; text: string; offset: number; time: string | null; createdAt: number | null }[];
    cards: number;
    /** Mermaid diagrams drawn, failed, still pending, and shown as source while their reply streams. */
    diagrams: { drawn: number; failed: number; pending: number; source: number };
    thinkingOpen: boolean;
    toolOpen: boolean;
    verdict: string;
    top: number;
    topSequence: string | null;
  };
  running: boolean;
  agentTurn: boolean;
  actions: { stop: boolean; send: boolean; canSend: boolean };
  /** The items the chat holds, shown or not: a turn's plain end isn't a row. */
  items: number;
  /** Whether the chat shows its system messages (the Widget Bar's Messages only switch, off). */
  showsSystem: boolean;
  /** The spinner's line under the transcript while a turn runs: the step's name and its start (ms since the epoch). */
  turnStatus: { step: string; sinceMs: string } | null;
  enterSends: boolean;
  anchor: string | null;
  draft: string;
  phase: string;
  canSend: boolean;
  questions: number;
  error: string | null;
  /** What the chat's failure line says, beside its Retry; null when it shows none. */
  failure: string | null;
  /** The agent's Claude Code command: what it's set to, what its CLI still runs when that's another, its profile's, and what a failed resume can revert to. */
  command: { setTo: string; runs: string | null; profile: string; resumeFailedFrom: string | null } | null;
}

export interface TabState {
  terminalID: number;
  previews: { id: number; path: string; revision: number; width: number; error: string | null }[];
  id: number;
  title: string;
  kind: 'shell' | 'workspace' | 'creatingWorkspace' | 'creationFailed' | 'agentSpace' | 'userInbox';
  /** An agent tab's status at a glance (`working`, `waiting`, `idle`, `pausing`, `failed`); null for other tabs and until its agent reports. */
  agentStatus: string | null;
  /** `none`, `starting`, `running` or `failed: <reason>`. */
  terminal: string;
  /** The PATH supplied by the core, before login-shell startup files run. */
  launchPath: string | null;
  /** Whether the tab's terminal is its window's first responder. */
  focused: boolean;
  /** The names of the layers on the tab's stack, bottom to top; `terminal` once its terminal runs. */
  layers: string[];
  /** The tab's task-creation progress page, while it has one. */
  progress: ProgressState | null;
}

/** A task-creation progress page; `action` is its button: `Cancel` while the creation runs, `Close` once it has failed. */
export interface ProgressState {
  title: string;
  steps: { label: string; state: 'active' | 'done' | 'failed' }[];
  outputLines: number;
  failure: string | null;
  action: 'Cancel' | 'Close';
}

/** The open New Task dialog; `repos` is its list as it shows, filtered. */
export interface NewTaskState {
  heading: 'New Task' | 'Duplicate Task';
  title: string;
  filter: string;
  /** What has the dialog's focus. */
  focus: 'title' | 'cloneRepo' | 'filter' | 'cancel' | 'create';
  repos: { name: string; selected: boolean; active: boolean }[];
}

/** A repo dialog's progress, once its operation has started. */
export interface RepoOperationState {
  title: string;
  steps: { label: string; state: 'active' | 'done' | 'failed' }[];
  failure: string | null;
  action: 'Cancel' | 'Close';
}

/** The open Add Repo dialog; `repos` is its list as it shows, filtered, with the one selected. */
export interface AddRepoState {
  workspacePath: string;
  filter: string;
  postfix: string;
  focus: 'filter' | 'postfix' | 'cancel' | 'add';
  repos: { name: string; selected: boolean }[];
  progress: RepoOperationState | null;
}

/** The open Clone Repo dialog; `hint` is its "Clones to:" line, null while the URL isn't clonable. */
export interface CloneRepoState {
  url: string;
  hint: string | null;
  focus: 'url' | 'cancel' | 'clone';
  progress: RepoOperationState | null;
}

/** The open profile form: the Settings Hub's New Profile row's, or else the first-run welcome's; `status` is null while the path is empty or unvalidated. */
export interface ProfileFormState {
  name: string;
  /** An existing profile's name replaces the one typed, and can't be edited. */
  nameLocked: boolean;
  path: string;
  status: { kind: 'new' } | { kind: 'existing'; name: string } | { kind: 'invalid'; error: string } | null;
  /** From an edit of the path until its validation is back. */
  validating: boolean;
  submitLabel: 'Create Profile' | 'Register Profile';
  canSubmit: boolean;
  focus: 'name' | 'path' | 'browse' | 'submit' | 'cancel' | null;
}

/** Fills in a field of the open profile form, as typing into it does, or clicks one of its buttons. */
export type ProfileFormAction =
  | { action: 'setName'; value: string }
  | { action: 'setPath'; value: string }
  | { action: 'submit' };

/** A setting of the focused row's scope as its card shows it; `input` is the revealed input's text, null while the setting is on Default. */
export interface SettingState {
  key: string;
  /** The selected segment's label: Set/Default, On/Off/Default, or the option. */
  segment: string | null;
  input?: string | null;
  showsSave?: boolean;
  /** The inherited value shown beside Default; null for a setting that doesn't show it. */
  hint: string | null;
  /** What the Agent card's threshold field says under it (its range, or what a stored value is used as); null otherwise. */
  note?: string | null;
}

/** The open Settings Hub; `detail` is the focused profile's, null on the User Defaults and the New Profile rows. */
export interface SettingsState {
  loaded: boolean;
  /** The section the detail shows. */
  section: SettingsSectionName;
  rows: { kind: 'userDefaults' | 'profile' | 'newProfile'; label: string; focused: boolean; active?: boolean }[];
  focused: string;
  detail: {
    name: string;
    path: string;
    active: boolean;
    repos: { name: string; source: string; path: string }[] | null;
  } | null;
  /** The focused row's settings, for the User Defaults (`profilePath` null) or a profile; `fields` are the ones shown. */
  scope: {
    profilePath: string | null; loaded: boolean; fields?: SettingState[];
    claude?: { loaded: boolean; effort: string; effortLevels: string[]; defaultModelOn: boolean; fields: { key: string; segment: string; hint: string; input: string | null; showsSave: boolean; suggestions: string[]; modelSuggestions: ModelSuggestionRow[] }[] };
    asana?: { isSet: boolean | null; canSave: boolean; hasDraft: boolean };
    /** The Models card: its list (or why it can't be read), the selected row, and the sheet that adds or edits an entry. */
    models?: {
      listing: 'loading' | 'entries' | 'unreadable'; message?: string; selected: string | null; canRemove: boolean;
      entries?: { id: string; name: string; family: string; version: string; answersAs: string[]; from: string }[];
      editor: {
        title: string; id: string; name: string; family: string; version: string; answersAs: string[]; canSave: boolean; savesTo: string;
        failure: string | null; refusals: Record<ModelEntryFieldName, string | null>; suggestedIDs: string[];
      } | null;
    };
    agent?: { loaded: boolean; inputsCleared: boolean; savingInputs: string[]; canPreview: boolean; previewText: string | null; previewError: string | null; inputs: { key: string; inputKey: string; value: string; stored: boolean; hint: string }[] };
  } | null;
}

export type SettingsSectionName = 'General' | 'Repos' | 'Models' | 'Agent system prompt' | 'Agent tools' | 'Look & feel' | 'Delete profile';

export type ModelEntryFieldName = 'id' | 'name' | 'family' | 'version';

/** A click on what the open Settings Hub draws: a master row, a section, a profile's button, or a settings card's control. */
export type SettingsAction =
  | { action: 'modelEntry'; do: 'add' | 'save' | 'cancel' | 'remove' }
  | { action: 'modelEntry'; do: 'select' | 'edit'; id: string }
  | { action: 'modelEntry'; do: 'type'; field: ModelEntryFieldName; value: string }
  | { action: 'modelEntry'; do: 'addAnswersAs'; value: string }
  | { action: 'knowledgeBase'; do: 'add' | 'save' | 'cancel' | 'remove' }
  | { action: 'knowledgeBase'; do: 'select' | 'edit' | 'kind' | 'repo' | 'folder' | 'purpose' | 'contribute'; value: string }
  | { action: 'selectRow'; label: string }
  | { action: 'selectSection'; label: SettingsSectionName }
  | { action: 'profileButton'; label: 'Clone Repo' | 'Delete' }
  | { action: 'selectSegment'; key: string; label: string }
  | { action: 'type'; key: string; value: string }
  | { action: 'commit'; key: string }
  | { action: 'save'; key: string }
  | { action: 'clear'; key: string }
  | { action: 'suggest'; key: string; label: string }
  | { action: 'addAgentInput'; key: string; value: string }
  | { action: 'saveAgentInput'; key: string; newKey?: string; value: string }
  | { action: 'defaultAgentInput'; key: string };

/** A click on what the open New Task dialog draws. */
export type NewTaskAction =
  | { action: 'toggleRepo'; name: string }
  | { action: 'create' }
  | { action: 'cloneRepo' };

/** A click on what the open Add Repo dialog draws; `progressAction` is its progress's Cancel, or Close once the add has failed. */
export type AddRepoAction =
  | { action: 'selectRepo'; name: string }
  | { action: 'submit' }
  | { action: 'progressAction' };

/** Typing the open Clone Repo dialog's URL (`setUrl`), or a click on what it draws. */
export type CloneRepoAction =
  | { action: 'setUrl'; value: string }
  | { action: 'submit' };

/** The open Workspace Hub; `items` is the list as it shows, filters applied. */
export interface HubState {
  /** What the list shows: the agents, or the workspaces of `category`. */
  kind: 'agents' | 'workspaces';
  agents: HubAgentsState;
  /** Until the workspaces' first listing in this opening is done, their list shows its placeholder. */
  loading: boolean;
  /** The first-run welcome, which shows instead of the list while there are no profiles. */
  welcome: boolean;
  category: 'Active' | 'Inactive' | 'All';
  filter: string;
  /** Whether a text field (the filter) has the keyboard focus. */
  filterFocused: boolean;
  items: { id: string; title: string; dot: 'clean' | 'modified' | 'pending' | 'error' }[];
  focused: string | null;
  /** The focused workspace's detail panel; `repos` is null while its status loads. */
  detail: {
    id: string;
    error: string | null;
    repos: { name: string; branch: string; detached: boolean; modified: number; untracked: number }[] | null;
  } | null;
  toast: string | null;
  /** The cheatsheet's scroll view, while it is open. */
  cheatsheet: { offset: number; contentHeight: number; viewportHeight: number } | null;
  /** The profile dropdown's trigger label: the selected profile's name. */
  profileLabel: string | null;
  /** The open header dropdown (the profiles), with its rows, separators left out. */
  menu: {
    kind: HubMenu;
    items: { kind: 'option' | 'action'; label: string; detail: string | null; checked: boolean; enabled: boolean }[];
  } | null;
}

export type HubMenu = 'profiles';

/** The open confirmation dialog; `focused` is the button Space would press. */
export interface DialogState {
  title: string;
  intro: string;
  items: { name: string; detail: string }[];
  confirmLabel: string;
  /** Null for a notice, which has only its confirm button. */
  cancelLabel: string | null;
  focused: 'confirm' | 'cancel';
}

/** A click on what the open hub draws: an action on its focused workspace, the Settings button, a dropdown's trigger, or a row of the open dropdown. */
export type HubAction =
  | { action: 'removeTask' }
  | { action: 'delete' }
  | { action: 'newTask' }
  | { action: 'duplicate' }
  | { action: 'addRepo' }
  | { action: 'settings' }
  | { action: 'toggleMenu'; menu: HubMenu }
  | { action: 'menuItem'; label: string };

export interface HealthState {
  loading: boolean;
  error: string | null;
  generation: number;
  version: string | null;
  sections: { title: string; items: { name: string; message: string }[] }[];
}

/** What the Workspace Hub draws of its agents (ADR-012). */
export interface HubAgentsState {
  loaded: boolean;
  focused: string | null;
  /** `status` is what the agent's tab shows, while it is open: `working`, `waiting`, `idle`, `pausing`, `paused` or `failed`. */
  items: { name: string; role: string | null; error: string | null; status: string | null }[];
}

/** A row of a model field's suggestions menu, in the menu's order: what it shows, and what picking it puts in the field. */
export interface ModelSuggestionRow {
  name: string;
  section: 'Aliases' | 'Model IDs';
  modelID: string;
  completion: string;
}

/** A link to a prompt section, by its inventory and name. */
export interface SectionLinkState {
  scope: 'global' | 'profile';
  name: string;
}

/** The open Prompt Sections page. */
export interface PromptSectionsState {
  global: { name: string; size: number; usedBy: string[]; problem: string | null }[] | null;
  profile: { name: string; size: number; usedBy: string[]; problem: string | null }[] | null;
  selected: SectionLinkState | null;
  draft: { name: string; content: string; dirty: boolean } | null;
  refusal: string | null;
}

export type PromptSectionsAction =
  | { action: 'open' | 'save' | 'close' }
  | { action: 'write'; scope: 'global' | 'profile' }
  | { action: 'select'; scope: 'global' | 'profile'; name: string }
  | { action: 'setName' | 'setContent'; value: string };

export interface NewAgentState {
  /** The template it uses (null until the profile's default is read), the ones it can pick, and the template's
   * sections, in order. */
  template: { scope: TemplateScope; name: string } | null;
  templates: { scope: TemplateScope; name: string }[];
  templateSections: string[];
  name: string;
  focus: string;
  canCreate: boolean;
  /** Who the agent will act as on GitHub, in a line. */
  githubIdentity: string;
  /** The template's fields; `source` is null for a field only the form fills. */
  fields: { key: string; value: string | null; source: string | null; saved: boolean }[];
  repos: { name: string; selected: boolean }[];
  progress: { steps: string[]; outcome: string | null } | null;
  keepCodingInstructions: boolean;
  model: string;
  modelNote: string;
  modelSuggestions: ModelSuggestionRow[];
  effort: string | null;
  effortLevels: string[];
  spacePath: string | null;
  /** Which knowledge bases the instructions list, as said under the repos; null when the profile has none. */
  bases: string | null;
  /** The rendered instructions, or why creation would fail. */
  preview: { text?: string; error?: string } | null;
}

export type HubAgentsAction = { action: 'newAgent' } | { action: 'open' | 'delete'; name: string };

export type NewAgentAction =
  | { action: 'setName'; value: string }
  | { action: 'setField'; key: string; value: string }
  | { action: 'setKeepCodingInstructions'; value: boolean }
  | { action: 'setModel'; value: string }
  | { action: 'setEffort'; value: string | null }
  | { action: 'toggleRepo'; name: string }
  | { action: 'save'; key: string }
  | { action: 'setGitHubIdentity' }
  | { action: 'create' }
  | { action: 'setTemplate'; scope: TemplateScope; name: string };

/** Where a template is kept, as the bridge names it. */
export type TemplateScope = 'builtIn' | 'global' | 'profile';

/** The open GitHub identity sheet, the New Agent dialog's or the active agent chat's. */
export interface GitHubIdentitySheetState {
  agent: string;
  kind: 'you' | 'token' | 'app';
  appID: string;
  home: 'file' | 'keychain';
  path: string;
  service: string;
  account: string;
  /** Whether anything pasted is still held: never once it's stored. */
  pasting: boolean;
  pasteRefused: string | null;
  guide: string[];
  itemStays: boolean;
  nextLaunch: boolean;
  canSave: boolean;
  canCheck: boolean;
  checked: 'checking' | { actsAs: string } | { refused: string } | null;
  refused: string | null;
}

export type GitHubIdentityAction =
  | { action: 'setKind'; value: 'you' | 'token' | 'app' }
  | { action: 'setHome'; value: 'file' | 'keychain' }
  | { action: 'setAppID' | 'setPath' | 'setRepo' | 'paste'; value: string }
  | { action: 'setKeychain'; service: string; account: string }
  | { action: 'check' | 'save' | 'cancel' };

export interface AppState {
  globalPaused: boolean;
  newAgent: NewAgentState | null;
  githubIdentitySheet: GitHubIdentitySheetState | null;
	palette: { items: { id: string; title: string }[]; selected: string | null; filter: string; focused: boolean } | null;
	/** Quick Open: the query, the hits as shown, the selected one, and the note an empty list has. */
	quickOpen: { query: string; hits: string[]; selected: string | null; answered: boolean; note: string | null; showIgnored: boolean; focused: boolean } | null;
	/** The files the Little Dev windows show, sorted. */
	littleDev: string[];
	repurpose: { title: string } | null;
  health: HealthState | null;
  /** The Usage page's rows, in its order (null until its counts are read); counts over the last 3, 7 and 21 days. */
  usage: { key: string; title: string; counts: [number, number, number]; lastUsed: string }[] | null | undefined;
  hub: HubState | null;
  dialog: DialogState | null;
  newTask: NewTaskState | null;
  addRepo: AddRepoState | null;
  cloneRepo: CloneRepoState | null;
  profileForm: ProfileFormState | null;
  settings: SettingsState | null;
  promptSections: PromptSectionsState | null;
  /** The toolbar's hint while Devora is held ("Pausing… (n of m)", then "Paused"); null while it isn't. */
  pauseIndicator: string | null;
  /** A quit waiting for the agents to stop cleanly; it goes on by itself once they have. */
  quitPending: boolean;
  /** The agents whose runtime is still live, out of every agent the core still holds. */
  runningAgents: { total: number; running: { name: string; tab: number | null; activity: 'turn' | 'question' | 'idle' | 'stopping' }[] };
  /** The open pause progress layer: who the hold still waits for, a waiting quit, or a shutdown's problems. */
  pauseProgress: { mode: 'pausing' | 'quitting' | 'problems'; buttons: string[]; problems: string[] } | null;
  /** The window's title as AppKit has it, or null without a window. */
  windowTitle: string | null;
  profiles: { name: string; path: string }[];
  selectedProfile: string | null;
  workspaces: { id: string; title: string; path: string; active: boolean }[];
  /** The error banners on screen, oldest first; `count` is how many times the message was shown while its banner was up. */
  errorBanners: { id: number; message: string; count: number }[];
  /** This run's log file. */
  logPath: string;
  /** Why the app state couldn't be opened at launch; the app waits for an answer (`startFresh`, or `quit`) meanwhile. */
  startupProblem:
    | { kind: 'stateInUse'; path: string }
    | { kind: 'stateUnreadable'; path: string; reason: string }
    | null;
  activeTab: number | null;
  tabs: TabState[];
  /** The terminals' font size, in points. */
  fontSize: number;
  /** The terminals' background now: the chosen palette's variant for the effective appearance. */
  terminalBackground: string;
  /** The User Defaults' Appearance, the app's effective appearance, and the system's. */
  appearance: { setting: 'automatic' | 'light' | 'dark'; effective: 'light' | 'dark'; system: 'light' | 'dark' };
  /** The names of the layers on the window stack, bottom to top. */
  windowLayers: string[];
  /** Whether a text field or text view has the keyboard focus. */
  editingText: boolean;
}

export type Modifier = 'shift' | 'control' | 'option' | 'command';

export type Command =
  | { command: 'openShell' }
  | { command: 'openWorkspace'; id: string }
  | { command: 'activateTab'; id: number }
  | { command: 'closeTab'; id: number }
  | { command: 'resizePreview'; tab: number; pane: number; width: number }
  | { command: 'startFresh' }
  | { command: 'setGlobalPaused'; paused: boolean }
  | { command: 'dismissError'; id: number };

export class BridgeError extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message);
  }
}

export interface UserInboxConversation {
  thread: number;
  subject: string;
  profile: string;
  unread: boolean;
  kind: 'question' | 'fyi' | 'suggestion' | null;
  messages: { sender: string; fromUser: boolean; body: string }[];
}

/** The toolbar's inbox button, and the inbox tab as it's drawn while it's open. */
export interface UserInboxView {
  button: { label: string; tooltip: string; enabled: boolean };
  unavailable?: string;
  conversations: UserInboxConversation[];
  tab: {
    active: boolean;
    filter: 'inbox' | 'all' | 'archived';
    rows: { thread: number; subject: string; unread: boolean; archived: boolean; tag: 'Question' | 'Suggestion' | null }[];
    selected: number | null;
    messages: { sender: string; fromUser: boolean; body: string; new: boolean }[];
    newDivider: boolean;
    /** The last scroll the open conversation's view made: to which message (its index; null for the conversation's start or end), whether to its end, and how many it has made. */
    scrolled: { message: number | null; toEnd: boolean; count: number } | null;
    /** Whether any of the New divider is on screen in the open conversation, as its view last measured; null without one. */
    dividerVisible: boolean | null;
    /** Whether the open conversation's view is at its start, at its end (the last message all in view); null before it measured. */
    atStart: boolean | null;
    atEnd: boolean | null;
    /** How far below the view's visible top the last scroll's message is, in points (negative above it). */
    scrolledMessageTop: number | null;
    replyTo: string | null;
    draft: string;
    replyRefusal: string | null;
    alert: string | null;
    deleteArchived: boolean;
    subscriptions: UserSubscriptionsView;
  } | null;
}

/** The user's own subscriptions as the inbox tab shows them. */
export interface UserSubscriptionsView {
  /** The card's count and attention label; the count is null before the core has said. */
  count: number | null;
  attention: string | null;
  /** The subscription the open conversation's footer removes, while it runs. */
  footer: number | null;
  /** What the footer says of a structured subscription, while it shows one. */
  footerNote: string | null;
  managing: boolean;
  subscribing: boolean;
  rows: { id: number; subject: string; watches: string; status: string; health: string }[];
  refusal: string | null;
  removing: number | null;
  form: { kind: string; subject: string; profile: string | null; canSubscribe: boolean };
}

export interface SubscribeForm {
  kind?: 'pullRequest' | 'command' | 'timer';
  subject?: string;
  pullRequest?: string;
  command?: string;
  everySeconds?: number;
  once?: boolean;
  structured?: boolean;
  inSeconds?: number;
  profile?: string;
}

export type UserInboxAction =
  | { action: 'open' }
  | { action: 'select'; thread: number | null }
  | { action: 'markNewFrom'; message: number }
  | { action: 'escape' | 'fillScreen' | 'archive' | 'unarchive' | 'markUnread' | 'delete' | 'deleteArchived' | 'confirm' | 'send' }
  | { action: 'filter'; filter: 'inbox' | 'all' | 'archived' }
  | { action: 'profile'; profile: string | null }
  | { action: 'type'; text: string }
  | { action: 'manage' | 'startSubscribing' | 'subscribe' | 'cancelSubscribing' | 'confirmRemoval' | 'doneManaging' }
  | ({ action: 'subscribeForm' } & SubscribeForm)
  | { action: 'removeSubscription'; id: number };

export class Bridge {
  constructor(private readonly port: number) {}

  state(): Promise<AppState> {
    return this.request('GET', '/test/state');
  }

  agentChat(): Promise<AgentChatState> {
    return this.request('GET', '/test/agent-chat');
  }

  async chatAction(action: string, text?: string): Promise<void> {
    await this.request('POST', '/test/agent-chat', { action, text });
  }

  /** Applies a Claude Code command to the agent, as its card's Apply does; resolves to why the core refused it, or null. */
  async setAgentCommand(command: string): Promise<string | null> {
    return (await this.setAgentCommandAnswer(command)).refused;
  }

  /** The command card's Apply, with all it answers: for a command that doesn't offer the agent's `model`, the models it does (`offered`, in the sheet's order) and those that keep the agent's effort. */
  async setAgentCommandAnswer(command: string): Promise<{ refused: string | null; model?: string; effort?: string | null; offered?: string[]; keepsEffort?: string[] }> {
    return await this.request('POST', '/test/agent-chat', { action: 'setCommand', text: command }) as { refused: string | null };
  }

  /** The switch sheet's Switch (or Switch and Restart): the agent to `command` with `model`, one it offers. Answers why the core refused it. */
  async switchAgentCommand(command: string, model: string): Promise<string | null> {
    return (await this.request('POST', '/test/agent-chat', { action: 'switchCommand', text: command, model }) as { refused: string | null }).refused;
  }

  /** The Widget Bar's Messages only switch, inverted: `show` turns it off. */
  async showSystemMessages(show: boolean): Promise<void> {
    await this.request('POST', '/test/agent-chat', { action: 'showSystem', value: show });
  }

  /** The context popover's threshold slider, or its Reset with `null`. */
  async setCompactThreshold(value: number | null): Promise<void> {
    await this.request('POST', '/test/agent-chat', { action: 'compactThreshold', value });
  }

  async setKeepPaused(value: boolean): Promise<void> {
    await this.request('POST', '/test/agent-chat', { action: 'keepPaused', value });
  }

  /** What the inbox popover shows, read afresh. */
  agentInbox(): Promise<AgentInbox> {
    return this.request('POST', '/test/agent-chat', { action: 'inbox' });
  }

  /** The inbox popover's Remove for subscription `id`, then its form's Remove, with `message` typed into it. */
  async removeSubscription(id: number, message: string): Promise<void> {
    await this.request('POST', '/test/agent-chat', { action: 'removeSubscription', id, text: message });
  }

  /** The inbox popover's drop button on the queued notification that says `line`. */
  async dropQueued(line: string): Promise<void> {
    await this.request('POST', '/test/agent-chat', { action: 'dropQueued', text: line });
  }

  /** What macOS would say of the Mac, which decides whether a failing subscription asks for the user. */
  async setSystemState(online: boolean, attended = true): Promise<void> {
    await this.request('POST', '/test/system-state', { online, attended });
  }

  guide(): Promise<{ text: string; background: string; error: string | null }> {
    return this.request('GET', '/test/guide');
  }

  /** Dispatches a store command and waits for it to finish; state changes reach `state()` on the next frame. */
  async dispatch(command: Command): Promise<void> {
    await this.request('POST', '/test/dispatch', command);
  }

  /** Presses one of the pause progress layer's buttons, by its title; with `quits`, the app may exit before it answers, so callers wait for the process to exit. */
  async pauseProgressButton(title: string, quits = false): Promise<void> {
    try {
      await this.request('POST', '/test/pause-progress', { action: 'press', title });
    } catch (error) {
      if (!quits || error instanceof BridgeError) throw error;
    }
  }

  /** Clicks the toolbar's pause status, which opens the pause progress popover. */
  async openPauseProgress(): Promise<void> {
    await this.request('POST', '/test/pause-progress', { action: 'open' });
  }

  /** Hides the pause progress popover, as Escape or a click elsewhere does. */
  async hidePauseProgress(): Promise<void> {
    await this.request('POST', '/test/pause-progress', { action: 'hide' });
  }

  /** Clicks an agent's Show in the pause progress layer. */
  async pauseProgressShow(name: string): Promise<void> {
    await this.request('POST', '/test/pause-progress', { action: 'show', name });
  }

  /** Closes the window as its close button does; the app may quit before this answers. */
  async closeWindow(): Promise<void> {
    try {
      await this.request('POST', '/test/window/close');
    } catch (error) {
      if (error instanceof BridgeError) throw error;
    }
  }

  /** Asks the app to quit, as the app menu's Quit does, or as "Interrupt and quit" does with `interrupt`; the app may exit before it answers, so callers wait for the process to exit. */
  async quit(interrupt = false): Promise<void> {
    try {
      await this.request('POST', '/test/quit', { interrupt });
    } catch (error) {
      if (error instanceof BridgeError) throw error;
    }
  }

  /** The scrollback and screen of a tab's terminal (the active tab's by default). */
  async terminalText(tab?: number): Promise<string> {
    const query = tab === undefined ? '' : `?tab=${tab}`;
    return (await this.request('GET', `/test/terminal/text${query}`)).text;
  }

  /** Types a line into a tab's terminal (the active tab's by default) and presses Return. */
  async typeLine(line: string, tab?: number): Promise<void> {
    await this.request('POST', '/test/terminal/type', { line, tab });
  }

  /**
   * Presses a key: the app makes the key-down AppKit would and sends it through its key router, then, unless the router consumes it, to the window's first responder.
   * `key` is a letter, a digit, `Minus`, `Equal`, `Slash`, `Space`, `Left`, `Right`, `Down`, `Up`, `Escape`, `Tab` or `Return`.
   * Returns whether the router consumed it, so that no view saw it.
   */
  async preview(pane: number): Promise<{ heading: string; mermaid: string; fill: string; htmlSandbox: boolean; scriptRan: string; fileStyle: string; images: {complete: boolean; width: number}[]; url: string }> {
    return this.request('GET', `/test/preview?pane=${pane}`);
  }
  async previewAction(pane: number, action: string): Promise<void> { await this.request('POST', '/test/preview/action', { pane, action }); }
  async closePreview(pane: number): Promise<void> { await this.request('POST', '/test/preview/close', { pane }); }
  /** Captures the app's window to a PNG at `path`; a capture that fails is only logged, so check that the file exists. */
  async snapshot(path: string): Promise<void> { await this.request('POST', '/test/snapshot', { path }); }

  async press(key: string, modifiers: Modifier[] = []): Promise<boolean> {
    return (await this.request('POST', '/test/key', { key, modifiers })).consumed;
  }

  async palette(action: 'shiftShift' | 'filter' | 'blur', value?: string): Promise<void> {
    await this.request('POST', '/test/palette', { action, value });
  }

  async quickOpenQuery(value: string): Promise<void> {
    await this.request('POST', '/test/quick-open', { action: 'query', value });
  }

  async repurpose(action: 'title' | 'confirm' | 'cancel', value?: string): Promise<void> {
    await this.request('POST', '/test/repurpose', { action, value });
  }

  /** Makes a tab's terminal the window's first responder, as a click into it would. */
  async focusTerminal(tab: number): Promise<void> {
    await this.request('POST', '/test/terminal/focus', { tab });
  }

  /** Clicks what the open Workspace Hub draws, as its buttons do; a disabled dropdown row is a 409. */
  async hub(action: HubAction): Promise<void> {
    await this.request('POST', '/test/hub', action);
  }

  /** Fills in or clicks the open profile form; a disabled submit is a 409. */
  async profileForm(action: ProfileFormAction): Promise<void> {
    await this.request('POST', '/test/profile-form', action);
  }

  /** Clicks what the open Settings Hub draws, or types into a revealed input of its cards; an action that writes returns
   * once its write has landed and its scope has read its settings again, so a check that follows means something. */
  async settings(action: SettingsAction): Promise<void> {
    try {
      await this.request('POST', '/test/settings', action, AbortSignal.timeout(SETTINGS_SETTLE_MS));
    } catch (error) {
      if ((error as Error).name !== 'TimeoutError') throw error;
      throw new Error(`the settings write didn't settle within ${SETTINGS_SETTLE_MS} ms: ${JSON.stringify(action)}`);
    }
  }

  /** Teardown: removes every window surface, the first-run welcome included, as Ember's `__test.layers.clear()`. */
  async clearWindowSurfaces(): Promise<void> {
    await this.request('POST', '/test/layers/clear');
  }

  /** Queues a notification for an agent of the selected profile, as a source in the core would; the agent needs no tab. */
  async notifyAgent(name: string, subject: string, line: string, pointer?: string): Promise<void> {
    await this.request('POST', '/test/agent-notify', { name, subject, line, pointer });
  }

  /** Clicks what the open New Task dialog draws. */
  /** Clicks what the Workspace Hub draws while it shows the agents. */
  async hubAgents(action: HubAgentsAction): Promise<void> {
    await this.request('POST', '/test/hub-agents', action);
  }

  /** The user inbox's conversations not archived, of every profile, newest first, each with its messages. */
  async userInbox(): Promise<UserInboxConversation[]> {
    return (await this.request('GET', '/test/user-inbox') as { conversations: UserInboxConversation[] }).conversations;
  }

  /** The toolbar's inbox button and the inbox tab, as drawn, with the core's conversations. */
  userInboxView(): Promise<UserInboxView> {
    return this.request('GET', '/test/user-inbox') as Promise<UserInboxView>;
  }

  /** Clicks or types what the inbox draws; a control that isn't there, or is disabled, is a 409. */
  async userInboxAction(action: UserInboxAction): Promise<void> {
    await this.request('POST', '/test/user-inbox', action);
  }

  /** The user's reply in a conversation, through the core, not the reply bar; resolves to why it was refused, or null. */
  async replyInUserInbox(thread: number, text: string): Promise<string | null> {
    return (await this.request('POST', '/test/user-inbox', { action: 'reply', thread, text }) as { refused: string | null }).refused;
  }

  /** Fills in or clicks the open GitHub identity sheet; `save` resolves to why it was refused, or null. */
  async githubIdentity(action: GitHubIdentityAction): Promise<string | null> {
    const answer = await this.request('POST', '/test/github-identity', action) as { refused?: string | null };
    return answer.refused ?? null;
  }

  /** Fills in or clicks the open New Agent dialog; a disabled Create is a 409. */
  async newAgent(action: NewAgentAction): Promise<void> {
    await this.request('POST', '/test/new-agent', action);
  }

  /** Opens, fills in or clicks the Prompt Sections page. */
  async promptSections(action: PromptSectionsAction): Promise<void> {
    await this.request('POST', '/test/prompt-sections', action);
  }

  async newTask(action: NewTaskAction): Promise<void> {
    await this.request('POST', '/test/new-task', action);
  }

  /** Clicks what the open Add Repo dialog draws. */
  async addRepo(action: AddRepoAction): Promise<void> {
    await this.request('POST', '/test/add-repo', action);
  }

  /** Fills in or clicks the open Clone Repo dialog. */
  async cloneRepo(action: CloneRepoAction): Promise<void> {
    await this.request('POST', '/test/clone-repo', action);
  }

  /** Clicks the button of a tab's progress page (the active tab's by default). */
  async progressAction(tab?: number): Promise<void> {
    await this.request('POST', '/test/progress', { tab });
  }

  /** Clicks a button of the open confirmation dialog. */
  async dialog(button: 'confirm' | 'cancel'): Promise<void> {
    await this.request('POST', '/test/dialog', { button });
  }

  /** The errors shown since the last scrape, which it clears, as Ember's `__scrapeErrors`. */
  async scrapeErrors(): Promise<string[]> {
    return (await this.request('POST', '/test/errors/scrape')).errors;
  }

  /**
   * Polls `read` until `done` accepts its value; a `BridgeError` (e.g. a terminal that isn't running yet) counts as not done.
   * Steps poll `state` rather than reading it once, since a change folds into it on the app's next frame.
   */
  async waitFor<T>(what: string, read: () => Promise<T>, done: (value: T) => boolean, timeoutMs = 10_000): Promise<T> {
    const start = Date.now();
    let last: T | BridgeError | undefined;
    for (;;) {
      try {
        last = await read();
        if (done(last)) return last;
      } catch (error) {
        if (!(error instanceof BridgeError)) throw error;
        last = error;
      }
      if (Date.now() - start >= timeoutMs) {
        const seen = last instanceof BridgeError ? last.message : JSON.stringify(last);
        throw new Error(`Timed out after ${timeoutMs}ms waiting for ${what}; last saw: ${seen}`);
      }
      await new Promise((r) => setTimeout(r, 100));
    }
  }

  private async request(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<any> {
    const response = await fetch(`http://127.0.0.1:${this.port}${path}`, {
      method,
      body: body === undefined ? undefined : JSON.stringify(body),
      signal,
    });
    const json = await response.json();
    if (!response.ok) throw new BridgeError(response.status, `${method} ${path}: ${json.error}`);
    return json;
  }
}
