// The Rust app that this file was made from is gone (roadmap 1706). It stays as it is until the pages in ui/ go.

/** Every command of the table: its kind, the window classes that may call it and its largest request in bytes. */
export const APP_COMMANDS = {
  demo_break: { kind: 'mutation', windows: ['main'], limit: 262144 },
  demo_job_start: { kind: 'mutation', windows: ['main', 'tray'], limit: 262144 },
  demo_reset: { kind: 'mutation', windows: ['main'], limit: 262144 },
  demo_status: { kind: 'query', windows: ['main', 'dialog'], limit: 262144 },
  demo_tray_repair: { kind: 'mutation', windows: ['tray'], limit: 262144 },
  demo_tray_state: { kind: 'query', windows: ['tray'], limit: 262144 },
} as const;

/** A command name of the table. */
export type AppCommand = keyof typeof APP_COMMANDS;
