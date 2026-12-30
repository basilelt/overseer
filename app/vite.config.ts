import { defineConfig, type Plugin } from 'vitest/config';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { selfUpdate } from './src/lib/mobile/self-update';

// ghostty-web inlines its WASM as a base64 data URL inside Ghostty.load(); terminal.ts loads the
// emitted ghostty-vt.wasm asset with Ghostty.load(url) instead, so that literal is dead weight.
// The other patches remove document listeners that ghostty-web never detaches, which kept
// every disposed terminal alive.
const PATCHES: [string | RegExp, string][] = [
  [/data:application\/wasm;base64,[A-Za-z0-9+/=]+/, 'data:application/wasm;base64,'],
  [
    'this.isOpen && typeof document < "u" && document.removeEventListener("mouseup", this.handleMouseUp)',
    'typeof document < "u" && document.removeEventListener("mouseup", this.handleMouseUp)',
  ],
  [/document\.addEventListener\("mousedown", \((\w+)\) => \{/, 'document.addEventListener("mousedown", this.boundDocumentMouseDownHandler = ($1) => {'],
  [
    'this.selectionChangedEmitter.dispose(), this.stopAutoScroll()',
    'this.selectionChangedEmitter.dispose(), this.stopAutoScroll(), this.boundDocumentMouseDownHandler && (document.removeEventListener("mousedown", this.boundDocumentMouseDownHandler), this.boundDocumentMouseDownHandler = null)',
  ],
  // Copy joins soft-wrapped rows instead of breaking a long command at the right margin. Only rows
  // on screen report wrapping; scrollback rows always read as unwrapped in this ghostty-web build.
  [
    /(\w) >= 0 \? (\w) = \2\.substring\(0, \1\) : \2 = "", (\w) \+= \2, (\w) < (\w) && \(\3 \+= `\n`\);/,
    'const sb = this.wasmTerm.getScrollbackLength(), wraps = $4 < $5 && $4 + 1 >= sb && this.wasmTerm.isRowWrapped($4 + 1 - sb); wraps || ($1 >= 0 ? $2 = $2.substring(0, $1) : $2 = ""), $3 += $2, $4 < $5 && !wraps && ($3 += `\n`);',
  ],
  [
    'clearSelection() {\n    if (!this.hasSelection())\n      return;\n    const A = this.normalizeSelection();\n    if (A)\n      for (let Q = A.startRow; Q <= A.endRow; Q++)\n        this.dirtySelectionRows.add(Q);',
    'clearSelection(A) {\n    if (typeof A == "string" && /^\\x1B\\[(?:<|M)/.test(A))\n      return;\n    if (!this.hasSelection())\n      return;\n    const B = this.normalizeSelection();\n    if (B)\n      for (let Q = B.startRow; Q <= B.endRow; Q++)\n        this.dirtySelectionRows.add(Q);',
  ],
  [
    '(w = this.selectionManager) == null || w.clearSelection(), this.awaitingEcho = !0, this.dataEmitter.fire(o)',
    '(w = this.selectionManager) == null || w.clearSelection(o), this.awaitingEcho = !0, this.dataEmitter.fire(o)',
  ],
  [
    'this.renderer.setSelectionManager(this.selectionManager), this.selectionManager.onSelectionChange',
    'this.renderer.setSelectionManager(this.selectionManager), A.__overseerSel = this.selectionManager, this.selectionManager.onSelectionChange',
  ],
  [
    'const Q = ((D = this.getModeCallback) == null ? void 0 : D.call(this, 1002)) ?? !1, g = ((o = this.getModeCallback) == null ? void 0 : o.call(this, 1003)) ?? !1;',
    'const S = this.container.__overseerSel;\n    if (S && S.isSelecting && S.dragThresholdMet)\n      return;\n    const Q = ((D = this.getModeCallback) == null ? void 0 : D.call(this, 1002)) ?? !1, g = ((o = this.getModeCallback) == null ? void 0 : o.call(this, 1003)) ?? !1;',
  ],
  // Shift+drag with mouse tracking on goes to the program; the shift bit is dropped from reports because tmux and vim name the event S-MouseDrag otherwise.
  [
    'A.addEventListener("mousedown", (Q) => {\n      if (Q.button === 0) {\n        A.parentElement && A.parentElement.focus();',
    'A.addEventListener("mousedown", (Q) => {\n      if (Q.button === 0 && !(Q.shiftKey && this.wasmTerm.hasMouseTracking())) {\n        A.parentElement && A.parentElement.focus();',
  ],
  [
    'A.shiftKey && (Q |= 4), A.metaKey && (Q |= 8)',
    'A.metaKey && (Q |= 8)',
  ],
  // Pasted and committed text goes through the same framing as src/lib/terminal/paste.ts (paste.test.ts holds both to one table).
  [
    '((g = this.getModeCallback) == null ? void 0 : g.call(this, 2004)) ?? !1 ? this.onDataCallback("\\x1B[200~" + A + "\\x1B[201~") : this.onDataCallback(A);\n  }',
    'A = A.replace(/\\x1b\\[20[01]~|[\\x00-\\x08\\x0b\\x0c\\x0e-\\x1f\\x7f-\\x9f]/g, ""), A && this.onDataCallback((((g = this.getModeCallback) == null ? void 0 : g.call(this, 2004)) ?? !1) ? "\\x1B[200~" + A + "\\x1B[201~" : A);\n  }\n  emitComposedText(A) {\n    const g = /^([^\\x00-\\x1f\\x7f-\\x9f]*)\\r?\\n$/.exec(A);\n    g ? this.onDataCallback(g[1] + "\\r") : this.emitTypedText(A);\n  }\n  emitTypedText(A) {\n    var g;\n    if (A.length < 2 || !/[\\x00-\\x1f\\x7f-\\x9f]/.test(A))\n      return this.onDataCallback(A);\n    this.emitPasteData((((g = this.getModeCallback) == null ? void 0 : g.call(this, 2004)) ?? !1) ? A : A.replace(/\\r?\\n/g, "\\r"));\n  }',
  ],
  ['this.onDataCallback(Q), this.recordCompositionData(Q);', 'this.emitComposedText(Q), this.recordCompositionData(Q);'],
  ['this.onDataCallback(E), g && this.recordBeforeInputData(g);', 'g ? (this.emitTypedText(g.length > 1 ? g : E), this.recordBeforeInputData(g)) : this.onDataCallback(E);'],
];

export function patchGhostty(code: string): string {
  for (const [from, to] of PATCHES) {
    const hits = typeof from === 'string' ? code.split(from).length - 1 : (code.match(new RegExp(from.source, 'g')) ?? []).length;
    if (hits !== 1) throw new Error(`ghostty-web patch matched ${hits} times, expected 1: ${from}`);
    code = code.replace(from, to);
  }
  return code;
}

function ghosttyPatches(): Plugin {
  return {
      name: 'ghostty-patches',
      transform(code, id) {
        const [file, query = ''] = id.split('?');
        if (!/ghostty-web[\\/]dist[\\/]ghostty-web\.js$/.test(file) || /(^|&)raw\b/.test(query)) return;
        return { code: patchGhostty(code), map: null };
      },
    };
  }

  export const WEB_CSP = [
    "default-src 'self'",
    "script-src 'self' 'wasm-unsafe-eval'",
    "style-src 'self' 'unsafe-inline'",
    "img-src 'self' data: blob:",
    "media-src 'self' blob:",
    "font-src 'self'",
    "connect-src 'self' ws: wss:",
    "worker-src 'self' blob:",
    "object-src 'none'",
    "base-uri 'none'",
    "form-action 'none'",
  ].join('; ');

  function webCsp(): Plugin {
    return {
      name: 'web-csp',
      transformIndexHtml: (html) => html.replace('<head>', `<head>\n    <meta http-equiv="Content-Security-Policy" content="${WEB_CSP}" />\n    <meta name="referrer" content="no-referrer" />`),
    };
  }

  export default defineConfig(({ mode }) => {
    const web = mode === 'web';
    return {
    base: web ? './' : '/',
    plugins: [svelte(), ghosttyPatches(), ...(web ? [webCsp()] : [])],
    clearScreen: false,
    optimizeDeps: { exclude: ['ghostty-web'] },
    define: { __SELF_UPDATE__: JSON.stringify(web ? false : selfUpdate()), 'import.meta.env.VITE_WEB': JSON.stringify(web ? '1' : '') },
    server: { port: 1420, strictPort: true, watch: { ignored: ['**/src-tauri/**'] } },
    build: {
      outDir: web ? 'dist-web' : 'dist',
      target: 'es2022',
      chunkSizeWarningLimit: 900,
      reportCompressedSize: true,
      rolldownOptions: {
        optimization: { inlineConst: true },
        output: {
          codeSplitting: {
            // Keeps rolldown's CJS interop runtime out of the lazy hljs chunk, which the entry would otherwise modulepreload.
            groups: [{ name: 'hljs-core', test: /highlight\.js\/lib\/core/ }],
          },
        },
      },
    },
    test: {
      environment: 'node',
      unstubGlobals: true,
      unstubEnvs: true,
      restoreMocks: true,
      setupFiles: ['src/test/pin-locale.ts', 'src/test/pin-platform.ts'],
      projects: [
        { extends: true, test: { name: 'unit', include: ['src/**/*.test.ts'], exclude: ['src/**/*.dom.test.ts', ...(process.env.SKIP_BUNDLE ? ['src/lib/perf/bundle.test.ts'] : [])] } },
        { extends: true, resolve: { conditions: ['browser'] }, test: { name: 'dom', environment: 'happy-dom', include: ['src/**/*.dom.test.ts'] } },
      ],
      css: { include: [/\.css\?raw$/] },
      coverage: {
        provider: 'v8',
        include: ['src/lib/**/*.ts'],
        exclude: ['src/**/*.test.ts', 'src/**/types.ts', 'src/**/strings.ts', 'src/**/mock*.ts', 'src/lib/i18n/*.ts'],
        reporter: ['text-summary', 'json-summary'],
        thresholds: { lines: 96.91, functions: 92.31, branches: 91.73, statements: 95.75 },
      },
    },
};
});
