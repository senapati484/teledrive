// WebAssembly bootstrap only. All application UI and behavior live in Rust.
import init from "./teledrive-ui.js";
init().catch(() => {
  document.getElementById("root").textContent = "TeleDrive could not load. Check that this native installation includes its WebAssembly assets.";
});
