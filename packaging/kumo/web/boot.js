import init from "./kumo.js";
// Runs Kumo's main(): iced puts its canvas in place of #iced.
init().catch((e) => {
  const box = document.getElementById("iced");
  if (box) {
    box.className = "failed";
    box.textContent = "Kumo could not start in this browser (WebAssembly and WebGL2 are needed): " + e;
  }
  console.error(e);
});
  
