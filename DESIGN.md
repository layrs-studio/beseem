# Beseem — design rules

These rules apply to everything a person sees: the app, the views the AI builds (through
the design kit and the builder's instructions in `crates/beseem-server/src/prompt.rs`),
and the words written by the AI in replies, tasks and memory summaries. Contributors and
AI agents working on Beseem follow them.

## 1. No "AI look"

Beseem must never look or sound generated. These are banned in the app, in the kit and in
built views:

- violet/blue gradients, gradient text, gradient buttons, glowing blobs or orbs, neon glows;
- glassmorphism (frosted blur panels) as a default surface;
- sparkles ✨, magic wands, stars, robot or brain icons to mean "AI";
- shimmering "thinking" text, pulsing gradient loaders;
- decorative emoji, "Hello 👋" greetings, "AI-powered", "magic", "supercharge" wording;
- the generic template: centered hero + gradient headline + grey rounded cards + pill
  buttons, all the same radius and the same soft shadow.

Words follow the same rule: no "Certainly!", "Great question", "I'd be happy to", "As an
AI", no enthusiasm markers, no emoji, no restating the request. Short, plain sentences, the
way a competent colleague writes.

## 2. Identity: paper and ink, panes of colour

Beseem builds tools out of panes (the logo is three panes). The look is tactile and
editorial, like good stationery:

- **Paper and ink.** A warm paper background, ink-dark text, ink outlines on the things you
  act on. Dark mode is ink paper with chalk-light text, not "grey-blue SaaS".
- **Flat, vivid colour.** Tomato (main action), cobalt, sun, mint, pink, teal — solid fills,
  never gradients. Each view gets its own colour, reused for its avatar, its header mark
  and its active state. Colour encodes meaning (status, category), it is not decoration.
- **Hard shadows.** Interactive surfaces sit on a solid offset shadow in ink colour
  (2–4 px). Pressing a button pushes it into its shadow.
- **Type with character.** Titles in Bricolage Grotesque (tight, bold); text in
  Instrument Sans. Numbers use tabular figures.
- **Texture, lightly.** A faint dot grid on the background, a marker highlight under the
  one word that matters. Nothing else.

## 3. Motion: alive, never noisy

- Things respond to the hand: buttons press in, cards lift and tilt a little on hover,
  avatars wiggle, toggles snap with a spring.
- Things arrive with intent: pages slide up, lists stagger, numbers count up, the marker
  highlight draws itself, a view under construction shows panes of colour assembling.
- Work in progress is shown by moving panes or a striped bar in the brand colours, not by
  shimmering text.
- 120–350 ms, spring or ease-out curves. Nothing loops forever except "work in progress".
  Everything is off under `prefers-reduced-motion`.

## 4. Light and dark

Every colour is a token with a light and a dark value; nothing is hard-coded. Both themes
are designed, checked and equally vibrant: accents get brighter in the dark, shadows get
deeper, outlines stay visible.
