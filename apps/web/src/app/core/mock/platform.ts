import { PlatformSettings } from '../models';

/** What a workspace starts with before anyone configures it. */
export function defaultSettings(): PlatformSettings {
  return {
    budget: {
      max_cost_per_task: 10,
      max_agent_runs: 10,
      max_total_tokens: 500_000,
      max_runtime_minutes: 60,
      warning_threshold_percent: 80,
      on_threshold: 'warn',
    },
    tool_policy: {
      network_mode: 'disabled',
      allowlist: [],
      denied_paths: ['/etc/**', '~/.ssh/**', '**/.env'],
      denied_commands: ['rm -rf /', 'sudo *'],
      escalation_default: 'human_approval',
    },
  };
}
