export interface ExtItem {
  id: string;
  title: string;
}

export interface ExtInfo {
  id: string;
  name: string;
  version?: string;
  description?: string;
  runtime?: 'native' | 'wasi';
  capabilities?: string[];
  commands?: ExtItem[];
  panels?: ExtItem[];
  tools?: { name: string; description: string }[];
  events?: string[];
  enabled: boolean;
  needsApproval?: boolean;
  newAccess?: string[];
  running: boolean;
  log?: boolean;
  error?: string;
}

export interface ExtReplace {
  id: string;
  name: string;
  version: string;
  path: string;
  installed: { name: string; version: string; path: string | null } | null;
  data: boolean;
  keepData: boolean;
  shown?: string;
}

export interface UiNode {
  type: string;
  children?: UiNode[];
  [key: string]: unknown;
}
