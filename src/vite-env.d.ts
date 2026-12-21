export {};

declare global {
  interface Window {
    showOpenFilePicker?: unknown;
  }
  interface InputEventTarget extends EventTarget {}
}
