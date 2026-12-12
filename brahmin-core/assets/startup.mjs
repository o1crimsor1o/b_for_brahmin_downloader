/**
 * The `<brahmin-startup>` loading screen: a two-headed Brahmin that looks around while the app
 * starts, then faces the user and fades out.
 *
 * Mount one element per cold launch, set `status` as startup progresses, listen for
 * `startup-complete`, then call `ready()`. The file has no imports because it is embedded in the
 * binary as `startup::COMPONENT_JS`. Colors come from the custom properties in `themes.css`.
 *
 * @module
 */

/**
 * Draws one head.
 *
 * @param {"left" | "right"} side Class that gives each head its own animation timing.
 * @param {number} x Horizontal position in the SVG.
 * @param {number} y Vertical position in the SVG.
 * @returns {string} SVG markup.
 */
const head = (side, x, y) => `
  <g transform="translate(${x} ${y})">
    <g class="head ${side}">
      <path d="M-20-15 Q-39-19-35-35 Q-28-26-14-24 M20-15 Q39-19 35-35 Q28-26 14-24"
        fill="var(--brahmin-accent)" />
      <path d="M-15-8 Q-39-20-39-6 Q-36 6-17 5 M15-8 Q39-20 39-6 Q36 6 17 5"
        fill="var(--brahmin-accent)" />
      <path d="M-23-8 Q-22-28 0-27 Q22-28 23-8 L19 13 Q0 29-19 13Z"
        fill="var(--brahmin-coat)" />
      <ellipse cy="12" rx="17" ry="10" fill="var(--brahmin-accent)" />
      <path d="M-6 11h1m10 0h1" stroke-linecap="round" />
      <g class="eyes" fill="var(--brahmin-ink)" stroke="none">
        <circle cx="-10" cy="-6" r="2.8" /><circle cx="10" cy="-6" r="2.8" />
      </g>
    </g>
  </g>`;

/** Shadow DOM content: styles, the Brahmin, the live status line, and the skip button. */
const markup = `
  <style>
    :host {
      display: grid;
      place-content: center;
      min-height: 100%;
      text-align: center;
      color: var(--text, #f7e8ec);
      background: var(--background, #191216);
      --brahmin-ink: var(--background, #191216);
      --brahmin-coat: var(--primary, #f4a3be);
      --brahmin-accent: var(--accent, #f4a3be);
      opacity: 1;
      transition: opacity 160ms ease;
    }
    :host([hidden]) { display: none; }
    :host([leaving]) { opacity: 0; }
    svg { width: min(72vw, 280px); margin-inline: auto; }
    .head { animation: look 2s ease-in-out infinite alternate; }
    .right { animation-duration: 2.7s; animation-delay: -1.4s; }
    .eyes { transform-origin: 0 -6px; animation: blink 4s infinite; }
    .right .eyes { animation-delay: -2s; }
    :host([ready]) .head, :host([ready]) .eyes { animation: none; }
    p { min-height: 1.5em; margin: 0.75rem 0; }
    button { justify-self: center; font: inherit; }
    @keyframes look {
      0%, 15% { transform: rotate(-11deg) translateX(-4px); }
      65%, 100% { transform: rotate(9deg) translateX(4px); }
    }
    @keyframes blink { 0%, 90%, 98%, 100% { transform: scaleY(1); } 94% { transform: scaleY(.1); } }
    @media (prefers-reduced-motion: reduce) {
      :host { transition: none; }
      .head, .eyes { animation: none; }
    }
  </style>
  <svg viewBox="0 0 240 155" aria-hidden="true" stroke="var(--brahmin-ink)" stroke-width="2.5">
    <path d="M51 91Q30 89 29 111" fill="none" stroke="var(--brahmin-accent)" />
    <path d="M57 102v39h13l9-29m73 0 6 29h13v-39" fill="var(--brahmin-coat)" />
    <path d="M45 94Q46 71 78 73L93 54 115 56 126 76 136 55 158 56 173 82
      Q191 102 174 116Q159 126 88 124Q46 123 45 94Z" fill="var(--brahmin-coat)" />
    ${head("left", 96, 47)}
    ${head("right", 150, 48)}
  </svg>
  <p role="status"></p>
  <button type="button" hidden>Continue</button>`;

/**
 * The startup screen element.
 *
 * @fires startup-complete Once, after the fade, when the main screen can be shown.
 * @example
 * const startup = document.createElement("brahmin-startup");
 * document.body.append(startup);
 * startup.status = "Loading catalog...";
 * startup.addEventListener("startup-complete", showMainScreen);
 * startup.ready();
 */
export class BrahminStartup extends HTMLElement {
  /** Live status line. */
  #status;
  /** Continue button, hidden until startup is ready. */
  #button;
  /** Creation time in milliseconds, for the minimum display time. */
  #started = performance.now();
  /** Whether startup has finished and skipping is allowed. */
  #ready = false;
  /** The pending transition step, if any. */
  #timer;
  /** Whether the fade has started. */
  #leaving = false;

  /** Builds the shadow DOM and wires up skipping by click, Escape, or Space. */
  constructor() {
    super();
    const root = this.attachShadow({ mode: "open" });
    root.innerHTML = markup;
    this.#status = root.querySelector("p");
    this.#button = root.querySelector("button");
    this.#button.addEventListener("click", () => this.#finish());
    this.addEventListener("click", () => this.#finish());
    this.addEventListener("keydown", (event) => {
      if (this.#ready && ["Escape", " "].includes(event.key)) {
        event.preventDefault();
        this.#finish();
      }
    });
  }

  /** Cancels the pending transition when the element is removed. */
  disconnectedCallback() {
    clearTimeout(this.#timer);
  }

  /**
   * Sets the text shown under the Brahmin.
   *
   * @param {string} value
   */
  set status(value) {
    this.#status.textContent = value;
  }

  /**
   * Starts the transition to the main screen. Later calls do nothing.
   *
   * The heads keep moving until the screen has been up for 800 ms, so a fast start does not flash.
   * They then face the user for 500 ms before the fade.
   */
  ready() {
    if (this.#ready) return;
    this.#ready = true;
    this.#button.hidden = false;
    this.#button.focus();
    this.#timer = setTimeout(() => {
      this.setAttribute("ready", "");
      this.#timer = setTimeout(() => this.#finish(), 500);
    }, Math.max(0, 800 - (performance.now() - this.#started)));
  }

  /** Fades out and reports completion. Does nothing before `ready()` or once the fade has started. */
  #finish() {
    if (!this.#ready || this.#leaving) return;
    this.#leaving = true;
    clearTimeout(this.#timer);
    this.setAttribute("leaving", "");
    this.#timer = setTimeout(() => {
      this.hidden = true;
      this.dispatchEvent(new Event("startup-complete", { bubbles: true }));
    }, matchMedia("(prefers-reduced-motion: reduce)").matches ? 0 : 160);
  }
}

customElements.define("brahmin-startup", BrahminStartup);
