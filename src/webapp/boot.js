// Loads the console. The version in this file's own address goes on to the other two, so a
// browser keeps them until the agent brings new ones.
const version = new URL(import.meta.url).search;
// the console needs the room of a window: phones get the light page
if (Math.min(screen.width, screen.height) < 600) {
  location.replace("/light");
} else {
  try {
    const { default: start } = await import("./app.js" + version);
    await start({ module_or_path: new URL("./app.wasm" + version, import.meta.url) });
  } catch (e) {
    console.error(e);
    document.documentElement.className = "failed";
  }
}
