/// <reference types="vite/client" />

interface ImportMetaEnv {
  /** Where the Minicoder server's API is (`/api` through the dev proxy).
   * Set by vite.config.ts when `MINICODER_SERVER` is. */
  readonly VITE_MINICODER_SERVER?: string;
}
