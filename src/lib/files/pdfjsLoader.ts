/**
 * Lazy singleton loader for PDF.js (`/pdfjs/pdf.min.js`).
 *
 * Avoids parsing the 313 KB PDF.js library synchronously in `<head>` on every
 * app launch when the user never opens a PDF or renders a PDF thumbnail.
 * Compatible with Tauri's `script-src 'self'` CSP because the script is served
 * from the app's own origin.
 */
const PDFJS_SCRIPT_SRC = "/pdfjs/pdf.min.js";
const PDFJS_WORKER_SRC = "/pdfjs/pdf.worker.min.js";

let loadPromise: Promise<any> | null = null;

function configureWorker(pdfjs: any): any {
  if (pdfjs && pdfjs.GlobalWorkerOptions && !pdfjs.GlobalWorkerOptions.workerSrc) {
    pdfjs.GlobalWorkerOptions.workerSrc = PDFJS_WORKER_SRC;
  }
  return pdfjs;
}

export function loadPdfJs(): Promise<any> {
  if (typeof window === "undefined") {
    return Promise.reject(new Error("PDF.js requires a browser environment"));
  }
  const existing = (window as any).pdfjsLib;
  if (existing) {
    return Promise.resolve(configureWorker(existing));
  }
  if (loadPromise) {
    return loadPromise;
  }

  loadPromise = new Promise((resolve, reject) => {
    const script = document.createElement("script");
    script.src = PDFJS_SCRIPT_SRC;
    script.async = true;
    script.onload = () => {
      const pdfjs = (window as any).pdfjsLib;
      if (pdfjs) {
        resolve(configureWorker(pdfjs));
      } else {
        loadPromise = null;
        reject(new Error("PDF.js script loaded but window.pdfjsLib is missing"));
      }
    };
    script.onerror = () => {
      script.remove();
      loadPromise = null;
      reject(new Error("Failed to load PDF.js script"));
    };
    document.head.appendChild(script);
  });

  return loadPromise;
}
