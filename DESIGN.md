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
- the generic template: centered hero with a gradient headline over identical grey cards,
  with no colour, texture or character of its own.

Words follow the same rule: no "Certainly!", "Great question", "I'd be happy to", "As an
AI", no enthusiasm markers, no emoji, no restating the request. Short, plain sentences, the
way a competent colleague writes.

## 2. Identity: "Bureau", a warm and comfortable desk

Beseem should feel like a well-kept desk: calm, warm, pleasant to come back to every day.

- **Warm paper.** Cream backgrounds, warm white surfaces, ink-brown text. Dark mode is a warm
  dark brown, never cold grey-blue.
- **Soft colour, one per view.** Six pairs, each a strong tone and a soft fill: sage, sky,
  honey, clay, rose, teal. Each view gets its own pair, reused for its avatar and its marks.
  Areas use the soft fill, small marks and text use the strong tone. Terracotta is the
  colour of main actions. Colour encodes meaning (status, category), it is not decoration.
- **Type.** Titles in Fraunces (serif, with italic for the one word that matters); text in
  DM Sans. Numbers use tabular figures.
- **Shapes.** Rounded corners (9–24 px), thin warm borders, light diffuse shadows.
- **The mark.** A B made of three panes (one tall, two square), in clay, sage and honey.

## 3. Motion: gentle and alive

- Things settle into place: pages and lists rise softly with a slight scale, one after
  another; dialogs and menus open with a soft spring.
- Things respond to the hand: buttons and cards lift on hover and give a little on press;
  avatars and icons nod.
- Work in progress breathes: three soft dots, tiles settling into a view under
  construction, a soft bar gliding along the top of a view being changed. No shimmering text.
- 150–450 ms, soft springs or ease-out curves. Nothing loops forever except "work in
  progress". Everything is off under `prefers-reduced-motion`.

## 4. Light and dark

Every colour is a token with a light and a dark value; nothing is hard-coded. Both themes
are designed, checked and equally warm: soft fills get deeper in the dark, strong tones get
lighter, text stays readable on every fill.
