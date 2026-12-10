// "Seu nome": shown to the broadcaster when you watch, and announced on
// the local network when you broadcast. Same storage key as the browser
// viewer page, defaults to the computer's name.
import { invoke } from "./tauri.js";

const KEY = "sp-name";
const input = () => document.getElementById("user-name");

export function getUserName() {
  return input().value.trim();
}

export async function setupName() {
  let name = localStorage.getItem(KEY);
  if (!name) {
    try {
      name = await invoke("computer_name");
    } catch {
      name = "";
    }
  }
  input().value = name || "";
  document.dispatchEvent(new Event("name-changed"));
  input().addEventListener("change", () => {
    localStorage.setItem(KEY, getUserName());
    document.dispatchEvent(new Event("name-changed"));
  });
}
