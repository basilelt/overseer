export type AcpState = 'starting' | 'ready' | 'busy' | 'stopped' | 'failed' | 'auth_required';

export interface AcpAgent {
  id: string;
  name: string;
  agent: string | null;
  installed: boolean;
  available: boolean;
  via: 'override' | 'binary' | 'npx' | 'uvx' | null;
  install: string;
}

export interface AcpMode {
  id: string;
  name: string;
  description?: string | null;
}

export interface AcpModes {
  currentModeId?: string;
  availableModes?: AcpMode[];
}

export interface AcpAuthMethod {
  id: string;
  name: string;
  description?: string | null;
}

export interface AcpCommand {
  name: string;
  description?: string;
}

export interface AcpPlanEntry {
  content: string;
  priority?: 'high' | 'medium' | 'low';
  status: 'pending' | 'in_progress' | 'completed';
}

export interface AcpSession {
  id: string;
  agent: string;
  name?: string | null;
  cwd: string;
  parent?: string | null;
  state: AcpState;
  needsInput?: boolean;
  error?: string | null;
  turnError?: string | null;
  stopReason?: string | null;
  unsent?: string | null;
  title?: string | null;
  agentInfo?: { name?: string; version?: string } | null;
  authMethods?: AcpAuthMethod[] | null;
  modes?: AcpModes | null;
  models?: { currentModelId?: string; availableModels?: { modelId: string; name: string }[] } | null;
  commands?: AcpCommand[] | null;
  plan?: AcpPlanEntry[] | null;
  turn?: number;
  lastReply?: string;
  next?: number;
  stderr?: string[];
  createdAt?: number;
  updatedAt?: number;
}

export interface NewAcpSession {
  agent: string;
  cwd: string;
  text?: string;
  mcp?: boolean;
}

export interface PermissionOption {
  optionId: string;
  name: string;
  kind: 'allow_once' | 'allow_always' | 'reject_once' | 'reject_always' | string;
}

export interface AcpToolCall {
  toolCallId: string;
  title?: string;
  kind?: string;
  status?: string;
  content?: AcpToolContent[];
  locations?: { path: string; line?: number }[];
  rawInput?: unknown;
  rawOutput?: unknown;
}

export type AcpToolContent =
  | { type: 'content'; content: { type: string; text?: string } }
  | { type: 'diff'; path: string; oldText?: string | null; newText: string }
  | { type: 'terminal'; terminalId: string }
  | { type: 'other'; name: string };

export interface AcpEvent {
  seq: number;
  at?: number;
  t: 'state' | 'prompt' | 'update' | 'permission' | 'permission_resolved' | 'turn_end' | 'sent' | 'taken_back' | 'notice' | 'error' | string;
  state?: string;
  error?: string;
  turn?: number;
  from?: number;
  content?: { type: string; text?: string }[];
  update?: { sessionUpdate: string; [k: string]: unknown };
  reqId?: string;
  toolCall?: AcpToolCall;
  options?: PermissionOption[];
  outcome?: unknown;
  stopReason?: string;
  text?: string;
  unsent?: boolean;
  message?: string;
}

export interface AcpEventsPage {
  events: AcpEvent[];
  next: number;
  gap: boolean;
  state: AcpState;
  needsInput: boolean;
}
