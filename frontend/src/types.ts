// Mirrors crates/core/src/model.rs.
export type TrackKind = "video" | "audio" | "subtitle";
export type Easing = "linear" | "hold" | "ease_in" | "ease_out" | "ease_in_out";
export type TransitionKind = "crossfade" | "dip" | "wipe_left" | "wipe_right" | "slide_left" | "slide_right" | "slide_up" | "slide_down" | "zoom" | "flash" | "blur" | "spin" | "glitch" | "whip";

export interface Settings {
  width: number;
  height: number;
  fps_num: number;
  fps_den: number;
  background: string;
}
export interface Word {
  text: string;
  start: number;
  end: number;
}
export interface TextStyle {
  font: string;
  size: number;
  weight: number;
  italic: boolean;
  uppercase: boolean;
  align: "left" | "center" | "right";
  color: string;
  highlight_color: string;
  outline_color: string;
  outline_width: number;
  box_color: string;
  shadow: boolean;
  max_width: number;
  animation: "none" | "fade" | "pop" | "slide_up" | "slide_left" | "bounce" | "zoom";
}
export type Content =
  | { type: "media"; media_id: string; source_in: number; speed: number }
  | { type: "text"; text: string; style: TextStyle; words?: Word[] }
  | { type: "solid"; color: string };
export interface Transform {
  x: number;
  y: number;
  scale: number;
  rotation: number;
  opacity: number;
  fit: "contain" | "cover";
  flip_h: boolean;
  flip_v: boolean;
  crop_left: number;
  crop_top: number;
  crop_right: number;
  crop_bottom: number;
}
export interface ColorAdjust {
  exposure: number;
  brightness: number;
  contrast: number;
  saturation: number;
  temperature: number;
  tint: number;
  shadows: number;
  highlights: number;
}
export interface Effects {
  blur: number;
  vignette: number;
  fade_in: number;
  fade_out: number;
  flash: number;
  glitch: number;
  shake: number;
  rgb_split: number;
  pixelate: number;
  grain: number;
  sharpen: number;
  scanlines: number;
  sepia: number;
  invert: number;
  posterize: number;
  mirror: number;
  blur_background: boolean;
  chroma_key?: ChromaKey;
}
export interface ChromaKey {
  color: string;
  tolerance: number;
  softness: number;
}
export interface AudioProcessing {
  denoise: number;
  voice_enhance: boolean;
  normalize: boolean;
}
export interface ClipAudio {
  muted: boolean;
  volume_db: number;
  pan: number;
  fade_in: number;
  fade_out: number;
  processing: AudioProcessing;
}
export interface Keyframe {
  time: number;
  value: number;
  easing: Easing;
}
export interface Transition {
  kind: TransitionKind;
  duration: number;
}
export interface Clip {
  id: string;
  name: string;
  start: number;
  duration: number;
  content: Content;
  /** Clips with the same link belong together, such as a picture and its sound. */
  link?: string;
  transform: Transform;
  color: ColorAdjust;
  effects: Effects;
  audio: ClipAudio;
  transition_in?: Transition;
  keyframes?: Record<string, Keyframe[]>;
}
export interface Track {
  id: string;
  kind: TrackKind;
  name: string;
  muted: boolean;
  solo: boolean;
  hidden: boolean;
  locked: boolean;
  volume_db: number;
  pan: number;
  clips: Clip[];
}
export interface Marker {
  id: string;
  time: number;
  label: string;
  color: string;
}
export interface Timeline {
  settings: Settings;
  tracks: Track[];
  markers: Marker[];
  master_volume_db: number;
}
export interface MediaInfo {
  kind: "video" | "audio" | "image";
  duration: number;
  width: number;
  height: number;
  has_audio: boolean;
}

export interface Project {
  id: string;
  name: string;
  revision: number;
  timeline: Timeline;
  duration: number;
  can_undo: boolean;
  can_redo: boolean;
  updated_at: number;
}
export interface ProjectSummary {
  id: string;
  name: string;
  updated_at: number;
}
export interface Media {
  id: string;
  name: string;
  size: number;
  status: "processing" | "ready" | "failed";
  error?: string;
  probe: { info: MediaInfo; fps: number; fps_num: number; fps_den: number; video_codec?: string; audio_codec?: string };
  filmstrip?: { interval: number; columns: number; count: number; tile_width: number; tile_height: number };
  analyses: string[];
}
export interface Task {
  id: string;
  project_id?: string;
  media_id?: string;
  kind: "import" | "analyze" | "ai" | "tool" | "render";
  status: "queued" | "running" | "waiting_approval" | "completed" | "failed" | "cancelled";
  progress: number;
  message: string;
  params: Record<string, any>;
  result?: Record<string, any>;
  error?: string;
  created_at: number;
}
export interface ChatMessage {
  id: number;
  task_id?: string;
  kind: "user" | "assistant" | "tool" | "plan" | "suggestions" | "error";
  content: Record<string, any>;
  created_at: number;
}
export interface Revision {
  id: number;
  label: string;
  actor: "user" | "ai" | "api";
  named: boolean;
  created_at: number;
}
export interface Plan {
  summary: string;
  steps: { title: string; detail: string }[];
  expected_seconds?: number | null;
}
export interface UserInfo {
  id: string;
  email: string;
  name: string;
  role: "admin" | "editor" | "viewer";
  disabled: boolean;
}
export type Purpose = "editing" | "video_analysis" | "image_recognition" | "audio_analysis" | "transcription" | "quality_control";
export interface UserSettings {
  models: Partial<Record<Purpose, { provider_id: string; model: string }>>;
  privacy: { local_only: boolean; transcripts: boolean; frames: boolean; audio: boolean };
  whisper_model: string;
  shortcuts: Record<string, string>;
  theme: "dark" | "light" | "system";
  learning: boolean;
  examples: boolean;
}
export interface StyleRule {
  /** Name of the habit for learned rules. */
  id: string;
  text: string;
  origin: "learned" | "told" | "own";
  enabled: boolean;
  /** Seen in `times` of the latest `of` videos. */
  times: number;
  of: number;
  value?: number | null;
  range?: { min: number; max: number; step: number; percent: boolean } | null;
}
export interface Style {
  learning: boolean;
  /** Corrected videos kept to train a model with. */
  examples: { count: number; bytes: number };
  rules: StyleRule[];
  noticed: StyleRule[];
  videos: { id: string; name: string; at: number; kept?: number | null; good?: boolean | null; reasons: string[]; changes: string[] }[];
}
export interface Provider {
  id: string;
  name: string;
  kind: string;
  base_url: string;
  has_key: boolean;
  local: boolean;
  prices: Record<string, { input: number; output: number; cached?: number | null }>;
}
export interface SystemInfo {
  version: string;
  desktop: boolean;
  import_dir: boolean;
  capabilities: { ffmpeg_version: string; encoders: { name: string; codec: string; hardware: string; available: boolean }[] };
  worker: { transcribe: boolean; detect: boolean; diarize: boolean };
}
export interface Profile {
  id: string;
  name: string;
  builtin: boolean;
  profile: {
    width: number;
    height: number;
    target_seconds: number;
    pace: string;
    captions: string;
    audience: string;
    loudness_lufs: number;
    instructions: string;
  };
}
export interface Usage {
  purpose: string;
  model: string;
  requests: number;
  input: number;
  cached: number;
  output: number;
  cost?: number | null;
}
