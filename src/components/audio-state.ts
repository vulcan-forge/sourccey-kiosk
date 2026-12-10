export type AudioState = {
  session_id: string;
  playback_allowed: boolean;
  microphone_allowed: boolean;
  playback_enabled: boolean;
  microphone_enabled: boolean;
  executor_available: boolean;
  execution_fenced: boolean;
  microphone_connected?: boolean | null;
  speaker_connected?: boolean | null;
  microphone_error?: string | null;
  speaker_error?: string | null;
  capturing?: boolean;
  playing?: boolean;
  last_error?: string | null;
  volume_supported?: boolean;
  volume_percent?: number | null;
  volume_error?: string | null;
  volume_pending?: boolean;
  capabilities?: {
    independent_switches?: boolean;
    continuous_listening?: boolean;
  };
  listening?: {
    capturing: boolean;
    error: string | null;
    dropped_chunks: number;
  } | null;
};
