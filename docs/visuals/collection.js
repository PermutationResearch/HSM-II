// Pins are percentages of the original desktop frame. A narrow capture is opt-in.
const collection = [
  {
    id: "app",
    name: "App Intel",
    type: "Data",
    title: "Explore",
    source: "app-intel · src/dashboard.html",
    mobile:
      "Move store and region above the scrolling sections. Keep rank and estimate on each tile when six columns become two.",
    note: "Local dashboard with fictional apps, icons, ranks and revenue bands. No live store data.",
    pins: [
      [
        39,
        16,
        "Name the comparison",
        "The headline carries the metric, store, time and market. Repeat that scope in an export so the numbers survive a screenshot.",
      ],
      [
        82,
        49,
        "Sort near the results",
        "Put the sort group immediately above the collection. Changing from revenue to downloads should change rank, unit and label together.",
      ],
      [
        13,
        86,
        "Keep evidence distinct",
        "The top badge is a chart position. The bottom band is a modeled range per day. Keep the estimate label attached at every width. Explain bounds when a rank is missing.",
      ],
    ],
  },
  {
    id: "agent",
    name: "Agent-Me",
    title: "Landing page",
    type: "Websites",
    source: "Agent-Me · frontend/dist",
    mobile:
      "Stack the two choices. Test the headline over the brightest part of the sky. Darken the backdrop locally if the white lettering fades.",
    pins: [
      [
        49,
        30,
        "Give type two jobs",
        "The sans line names the subject. The italic line changes the rhythm for the ownership claim. Keep this pairing out of long instructions.",
      ],
      [
        50,
        51,
        "Make consent legible",
        "Review and submission are distinct decisions. In a new flow, make private review the starting action and show the selected material before submission.",
      ],
      [
        70,
        79,
        "Reserve space in the image",
        "The horizon sits below the controls. Choose a mobile crop deliberately rather than trusting a centered cover image.",
      ],
    ],
  },
  {
    id: "atlas",
    name: "Company OS",
    title: "Harness Atlas",
    type: "Editorial",
    source: "web_interface/company-os-harness-atlas.html",
    mobile:
      "The count moves under the headline. Preserve its denominator and qualification on the same screen.",
    pins: [
      [
        19,
        51,
        "Break at a change of thought",
        "A roman statement leads into a softer italic phrase. Use line breaks to preserve the cadence, then test with larger text.",
      ],
      [
        80,
        63,
        "Attach a denominator",
        "A single 17 has little meaning alone. The denominator and coverage labels let a reader judge what remains unproven. These are historical figures.",
      ],
    ],
  },
  {
    id: "slop",
    name: "Slop/acc",
    title: "Template gallery",
    type: "Websites",
    source: "Video Studio · cloud/public/index.html",
    mobile:
      "Move the wall of examples under the actions. Keep a still poster when motion is reduced.",
    pins: [
      [
        19,
        39,
        "Write into negative space",
        "Black gives the three-line headline an uninterrupted reading area. The media fades before it reaches the copy.",
      ],
      [
        76,
        33,
        "Show variety through output",
        "One angled collection demonstrates multiple formats. A single action starts creation. Preserve the button position while previews load.",
      ],
    ],
  },
  {
    id: "geosition",
    name: "GEOSITION",
    title: "Product search",
    type: "Websites",
    pins: [
      [
        27,
        23,
        "Make one offer",
        "The headline and domain check occupy the same left edge. Secondary exploration stays quieter.",
      ],
      [
        48,
        67,
        "Pair images by contrast",
        "Acid green against burnt orange creates the break. Matching crops and a shared baseline let the subjects supply the contrast.",
      ],
    ],
  },
  {
    id: "site",
    name: "Company OS",
    title: "Homepage",
    type: "Websites",
    source: "web_interface/company-os-site/home.css",
    mobile:
      "Keep Docs, Download and the primary action reachable. The workspace preview drops below the fold, so retain the link to proof.",
    pins: [
      [
        50,
        25,
        "Protect the reading area",
        "Sky behind the statement, warm horizon near the product. Keep the moving texture away from small text and verify the still frame.",
      ],
      [
        50,
        48,
        "Qualify the promise",
        "Access status belongs beside the invitation. A visitor should know which actions are available before clicking.",
      ],
      [
        51,
        85,
        "Show how work looks",
        "The product preview connects the headline to a concrete task. Mark simulations explicitly and provide a text alternative.",
      ],
    ],
  },
  {
    id: "app-intel-trends",
    name: "App Intel",
    title: "Market map",
    type: "Data",
    note: "Archived portfolio example. The date window and market values are historical.",
    pins: [
      [
        24,
        21,
        "State the window",
        "Keep period, population and change together. A percentage without a baseline can mislead.",
      ],
      [
        28,
        77,
        "Explain each encoding",
        "Area represents revenue and color represents growth. Pair each tile with a name and value, and supply a sortable table for exact comparisons.",
      ],
    ],
  },
  {
    id: "sentinel",
    name: "Sentinel",
    title: "Pilot invitation",
    type: "Websites",
    source: "Sentinel Website · index.html + styles.css",
    mobile:
      "The local 390 px capture measured 610 px of document width. Treat this as an overflow warning. Isolate the offending region and test keyboard reach before reuse.",
    pins: [
      [
        59,
        35,
        "Emphasize one word",
        "The lime italic word echoes the action while the rest of the sentence stays quiet. Check readability over the whole image.",
      ],
      [
        35,
        63,
        "Set expectations",
        "Connect the pilot invitation to its limited scope. A secondary path lets a visitor inspect the process first.",
      ],
    ],
  },
  {
    id: "research-options-smile",
    name: "Research Desk",
    title: "Evidence panel",
    type: "Data",
    pins: [
      [
        38,
        45,
        "Lead with the answer",
        "Keep the question and the answer in the reading column. Align the table by strike so the user can check the claim.",
      ],
      [
        81,
        52,
        "Put the chart within reach",
        "The evidence rail holds the curve, axes and scope. On narrow screens open it from the claim and return focus to that claim.",
      ],
    ],
  },
  {
    id: "personal",
    name: "Personal site",
    title: "Project shelf",
    type: "Editorial",
    source: "Personal Site · index.html + home.js",
    mobile:
      "Three thumbnails stay in one row. Keep View all accessible by keyboard and offer the same destinations without the intro.",
    pins: [
      [
        47,
        22,
        "Let the voice lead",
        "A narrow column keeps first-person copy readable against a large dark field. Match the measure of the previews to the paragraph.",
      ],
      [
        51,
        71,
        "Give the index a job",
        "The small shelf offers three starting points and an explicit path to the rest. Preserve the reader’s position on return.",
      ],
    ],
  },
  {
    id: "lieu",
    name: "Lieu",
    title: "Ask",
    type: "Workspaces",
    source: "Lieu · src/lieu/web/ask.html",
    mobile:
      "Collapse the two navigation rails while leaving new research, history and the question visible.",
    pins: [
      [
        50,
        52,
        "Start with the question",
        "Give the composer the center when there is no conversation. Keep attachments and submit in the field’s frame.",
      ],
      [
        57,
        70,
        "Offer plausible starts",
        "Examples vary the question, location and data type. Use the operator’s language and leave the prompt editable.",
      ],
    ],
  },
  {
    id: "velora",
    name: "Gestion Velora",
    title: "Property services",
    type: "Websites",
    source: "Gestion Velora Website · dist/index.html",
    mobile:
      "Navigation compresses into a menu while language and appearance remain available. Check the longer French labels and the contrast over the building.",
    pins: [
      [
        51,
        36,
        "Use recognizable context",
        "The building establishes place. A centered serif headline occupies the shaded section of the photograph.",
      ],
      [
        50,
        73,
        "Name the next conversation",
        "The contact action names a human team. Carry the selected language into the form, its validation and the confirmation.",
      ],
    ],
  },
  {
    id: "gridray",
    name: "Gridray",
    title: "Measurement overlay",
    type: "Tools",
    pins: [
      [
        36,
        40,
        "Anchor labels to geometry",
        "Draw outlines where the measurement is made and keep the unit attached. Offer single-element inspection when labels collide.",
      ],
      [
        79,
        87,
        "Keep export separate",
        "Copying an image and copying a specification serve different jobs. Name both and confirm which reached the clipboard.",
      ],
    ],
  },
  {
    id: "agent-me",
    name: "Agent-Me",
    title: "Activity review",
    type: "Workspaces",
    pins: [
      [
        25,
        25,
        "Mark sample data",
        "Keep the sample marker by the title. Never let an example count read like a live selection.",
      ],
      [
        80,
        63,
        "Expose the selection",
        "The count and export action share a side panel. Changing a filter must leave the actual selection visible before sharing.",
      ],
    ],
  },
  {
    id: "hearth",
    name: "Hearth",
    title: "Research workspace",
    type: "Workspaces",
    pins: [
      [
        46,
        40,
        "Keep one work surface",
        "Navigation sits left and tools sit right. Give the center enough room for the answer and collapse peripheral panes first.",
      ],
      [
        72,
        16,
        "Separate actors",
        "The agents panel makes ongoing work inspectable alongside the session. Distinguish running, disconnected and waiting for a person.",
      ],
    ],
  },
  {
    id: "company-hsm-proof",
    name: "Company OS",
    title: "Approval example",
    type: "Workspaces",
    note: "Portfolio preview of a marketing demonstration. No live approvals.",
    pins: [
      [
        36,
        66,
        "Separate the queue from the decision",
        "Keep the selected item visible while the reviewer inspects it. Preserve selection when they return.",
      ],
      [
        76,
        61,
        "Keep authority in context",
        "Show what is proposed, who can approve and which evidence is available. An approval grants permission. Track the actual result separately.",
      ],
    ],
  },
  {
    id: "research",
    name: "Research Desk",
    title: "New question",
    type: "Workspaces",
    source: "web/research/ui/local-workspace.html",
    mobile:
      "The rail retreats and the composer stays near the bottom. Check with a software keyboard and a multiline prompt.",
    pins: [
      [
        15,
        13,
        "Keep history recoverable",
        "The rail supports returning users without requiring a project choice before a first question.",
      ],
      [
        54,
        84,
        "Keep the input stable",
        "Reserve the same bottom space as answers arrive. Make model availability, attachments and submission independently legible.",
      ],
    ],
  },
  {
    id: "x-cozy-theme",
    name: "X Cozy Theme",
    title: "Studio",
    type: "Tools",
    pins: [
      [
        80,
        13,
        "Separate reversible controls",
        "Keep undo, enable and dismiss distinct. Dismissing the panel should not erase the chosen theme.",
      ],
      [
        54,
        70,
        "Preview the result",
        "Show the actual panel, ink and accent inside each swatch. A checkmark identifies the selected theme without relying on hue.",
      ],
    ],
  },
  {
    id: "pricing",
    name: "Company OS",
    title: "Pricing preview",
    type: "Websites",
    source: "web_interface/pricing.html",
    note: "Illustrative pricing in the source. No current offer is implied.",
    mobile:
      "Stack plans in the same order. Keep the unit and preview caveat next to each price, especially below the fold.",
    pins: [
      [
        51,
        49,
        "State the commercial status",
        "An illustrative price needs a conspicuous qualifier. Small uppercase copy can get lost at this distance.",
      ],
      [
        51,
        76,
        "Make the plans comparable",
        "Match the baseline of the price, billing unit and principal limit across tiers. Toggle periods without shifting the columns.",
      ],
    ],
  },
  {
    id: "market",
    name: "Market Desk",
    title: "Live Tape",
    type: "Data",
    source: "web/market-desk/index.html + win98.css",
    note: "Reconstruction. Offline connection state only.",
    mobile:
      "Keep time range and venue above the feed. Confine horizontal scroll to the table and retain the first identifying column.",
    pins: [
      [
        26,
        42,
        "Keep scope visible",
        "A persistent range and venue prevent comparisons across different markets. The period must survive refreshes.",
      ],
      [
        41,
        62,
        "Flag stale or simulated inputs",
        "An offline or replaying tape needs a durable text label. Avoid placing the only warning inside a scrolling log.",
      ],
    ],
  },
  {
    id: "geosition-audit",
    name: "GEOSITION",
    title: "Workspace overview",
    type: "Websites",
    pins: [
      [
        22,
        29,
        "Describe the outcome",
        "Use the short heading for orientation, then name the objects that share this space.",
      ],
      [
        68,
        37,
        "Pair the claim with the interface",
        "A screenshot can establish structure. Link to an enlarged view before asking readers to interpret small values.",
      ],
    ],
  },
  {
    id: "company-hsm-docs",
    name: "Company OS",
    title: "Handbook",
    type: "Editorial",
    pins: [
      [
        12,
        37,
        "Separate navigation scales",
        "The left tree changes document. The right outline moves within it. Keep the current page and current section distinct.",
      ],
      [
        45,
        38,
        "Constrain the reading measure",
        "Hold the text column steady as sidebars open. Reserve monospace for examples where alignment carries meaning.",
      ],
    ],
  },
  {
    id: "dwelling",
    name: "Dwelling",
    title: "First property",
    type: "Workspaces",
    source: "Dwelling · apps/web/dist",
    note: "Disconnected build with a property error visible.",
    mobile:
      "The property rail collapses. Retain the distinction between an unavailable property list and a truly empty account.",
    pins: [
      [
        56,
        18,
        "Resolve the failure first",
        "The error conflicts with the invitation to create a first record. A failed read needs retry before an empty state can be trusted.",
      ],
      [
        42,
        67,
        "Explain the device handoff",
        "Name what can happen in the browser and what requires a scanning device before creation.",
      ],
    ],
  },
  {
    id: "pine",
    name: "Pinechart",
    title: "Chart unavailable",
    type: "Data",
    source: "Pinechart · dist/index.html",
    note: "Offline capture. No market connection.",
    mobile:
      "Keep symbol and interval visible as the watchlist moves away. Place a recovery action beside the missing chart.",
    pins: [
      [
        32,
        14,
        "Explain missing marks",
        "When a chart cannot load, retain the selected symbol and interval. Offer retry without inventing a flat series.",
      ],
      [
        86,
        55,
        "Separate selection from evidence",
        "A watchlist can remain usable when quotes are unavailable. Use explicit missing values and avoid stale directional color.",
      ],
    ],
  },
  {
    id: "music",
    name: "Song Lesson",
    title: "Playback",
    type: "Tools",
    source: "Song Lesson · web/index.html",
    mobile:
      "Preserve the playhead, elapsed time and primary playback control. Fold secondary modes into a labelled menu.",
    pins: [
      [
        31,
        79,
        "Keep a shared time axis",
        "Align the playhead with the track and time controls. Let keyboard steps move in predictable increments.",
      ],
      [
        82,
        17,
        "Make empty states useful",
        "No lessons yet needs an import or start path. Disable controls that require a loaded lesson.",
      ],
    ],
  },
  {
    id: "voice",
    name: "Voice Commander",
    title: "Command preview",
    type: "Tools",
    source: "Voice Commander · public/index.html",
    note: "Offline preview with a settings error.",
    mobile:
      "The preview follows status. Ensure errors stay beside the triggering command after stacking.",
    pins: [
      [
        72,
        49,
        "Separate recording from execution",
        "Put the transcript beside the preview and name the target of the command before applying an effect.",
      ],
      [
        72,
        68,
        "Translate raw exceptions",
        "An internal settings error needs a plain-language explanation and a retry. Keep diagnostic detail expandable.",
      ],
    ],
  },
  {
    id: "nestreva",
    name: "ManagerSyndicat",
    title: "Marketing archive",
    type: "Websites",
    source: "Nestreva marketing checkout · dist/index.html",
    note: "Stored build branded ManagerSyndicat. Current Nestreva identity unverified.",
    mobile:
      "The two account destinations compete for a narrow header. Stack them deliberately and test both language variants.",
    pins: [
      [
        31,
        29,
        "Choose one language per journey",
        "This saved build mixes an English headline with French copy. Keep a consistent locale from the first heading to sign-in.",
      ],
      [
        72,
        5,
        "Route by role",
        "Keep management and resident paths separate. Use the same role names on the sign-in screen.",
      ],
    ],
  },
  {
    id: "ai-history-kit",
    name: "AI History Kit",
    title: "Terminal example",
    type: "Tools",
    pins: [
      [
        29,
        23,
        "Show the exact invocation",
        "Pair one command with the resulting summary. Label demo input and keep all identifying paths out of screenshots.",
      ],
      [
        38,
        66,
        "Make output scannable",
        "Align timestamps and sources so a reader can locate the matching line. Never depend on terminal color alone.",
      ],
    ],
  },
  {
    id: "research-landing",
    name: "Research Desk",
    title: "Entry screen",
    type: "Editorial",
    pins: [
      [
        49,
        48,
        "Create a single focal point",
        "A bright wordmark on a low-contrast texture creates a memorable threshold. Keep an obvious route past it.",
      ],
      [
        76,
        23,
        "Limit atmosphere",
        "Keep the texture on the entry screen. Remove it behind tables, explanations and evidence.",
      ],
    ],
  },
];
