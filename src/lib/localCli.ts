export const localCliProviders = {
  claude_code: {
    label: 'Claude Code',
    authCommand: 'claude_code_auth',
    loginCommand: 'claude auth login',
    installUrl: 'https://code.claude.com/docs/en/setup',
  },
  codex_cli: {
    label: 'OpenAI Codex CLI',
    authCommand: 'codex_cli_auth',
    loginCommand: 'codex login',
    installUrl: 'https://developers.openai.com/codex/cli',
  },
} as const;

export type LocalCliProvider = keyof typeof localCliProviders;

export function isLocalCliProvider(value: string | undefined): value is LocalCliProvider {
  return value === 'claude_code' || value === 'codex_cli';
}

export const localCliOptions = Object.entries(localCliProviders).map(([value, { label }]) => ({ value, label }));
