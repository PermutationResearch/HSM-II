"use client";

import { useEffect, useState } from "react";
import {
  ChromeIcon,
  FigmaIcon,
  GithubIcon,
  GitlabIcon,
  GoogleDocIcon,
  GoogleDriveIcon,
  GoogleIcon,
  GoogleSheetIcon,
  LayersLogoIcon,
  Mail01Icon,
  MetaIcon,
  MicrosoftIcon,
  Notion01Icon,
  ShopifyIcon,
  SlackIcon,
  SpotifyIcon,
  StripeIcon,
  VimeoIcon,
  YoutubeIcon,
} from "@hugeicons/core-free-icons";
import { HugeiconsIcon, type IconSvgElement } from "@hugeicons/react";
import { cn } from "@/app/lib/utils";

type ConnectorBrandMarkProps = {
  brandKey?: string;
  label: string;
  logoUrl?: string;
  size?: "sm" | "md" | "lg";
  className?: string;
};

const LOCAL_BRAND_ICONS = {
  anilist: LayersLogoIcon,
  chrome: ChromeIcon,
  executor: LayersLogoIcon,
  figma: FigmaIcon,
  github: GithubIcon,
  gitlab: GitlabIcon,
  gmail: GoogleIcon,
  google: GoogleIcon,
  google_ads: GoogleIcon,
  google_analytics: GoogleIcon,
  google_calendar: GoogleIcon,
  google_docs: GoogleDocIcon,
  google_drive: GoogleDriveIcon,
  google_slides: GoogleDocIcon,
  google_sheets: GoogleSheetIcon,
  imap_smtp: Mail01Icon,
  microsoft: MicrosoftIcon,
  microsoft_graph: MicrosoftIcon,
  meta: MetaIcon,
  meta_ads: MetaIcon,
  notion: Notion01Icon,
  shopify: ShopifyIcon,
  slack: SlackIcon,
  spotify: SpotifyIcon,
  stripe: StripeIcon,
  vimeo: VimeoIcon,
  youtube: YoutubeIcon,
} satisfies Readonly<Record<string, IconSvgElement>>;

const BRAND_COLORS = {
  anilist: "#5d8bff",
  anthropic: "#d97757",
  browser_use: "#f59e0b",
  chrome: "#8ab4f8",
  executor: "#e8e8e8",
  figma: "#f24e1e",
  github: "#f0f6fc",
  gitlab: "#fc6d26",
  gmail: "#ea4335",
  google: "#4285f4",
  google_calendar: "#4285f4",
  google_docs: "#4285f4",
  google_drive: "#34a853",
  google_slides: "#fbbc04",
  google_sheets: "#34a853",
  imap_smtp: "#60a5fa",
  microsoft: "#5b9bf6",
  microsoft_graph: "#5b9bf6",
  meta: "#5b9bf6",
  meta_ads: "#5b9bf6",
  notion: "#f5f5f5",
  shopify: "#95bf47",
  slack: "#36c5f0",
  spotify: "#1ed760",
  stripe: "#8b7cf6",
  vimeo: "#1ab7ea",
  youtube: "#ff4d4f",
} satisfies Readonly<Record<string, string>>;

const SIMPLE_ICON_SLUGS = {
  anilist: "anilist",
  anthropic: "anthropic",
  asana: "asana",
  axiom: "axiom",
  browserbase: "browserbase",
  browser_use: "browseruse",
  cloudflare: "cloudflare",
  chrome: "googlechrome",
  context7: "context7",
  deepwiki: "deepwiki",
  digitalocean: "digitalocean",
  exa: "exa",
  figma: "figma",
  firecrawl: "firecrawl",
  github: "github",
  gitlab: "gitlab",
  gmail: "gmail",
  google: "google",
  google_ads: "googleads",
  google_analytics: "googleanalytics",
  google_calendar: "googlecalendar",
  google_docs: "googledocs",
  google_drive: "googledrive",
  google_slides: "googleslides",
  google_sheets: "googlesheets",
  linear: "linear",
  microsoft: "microsoft",
  monday: "monday",
  neon: "neon",
  openai: "openai",
  openrouter: "openrouter",
  posthog: "posthog",
  resend: "resend",
  sentry: "sentry",
  shopify: "shopify",
  slack: "slack",
  spotify: "spotify",
  stripe: "stripe",
  tavily: "tavily",
  tiktok_ads: "tiktok",
  twilio: "twilio",
  valtown: "val-town",
  vercel: "vercel",
  vimeo: "vimeo",
  youtube: "youtube",
  xai: "xai",
} satisfies Readonly<Record<string, string>>;

// Executor uses this same logo service for its connector catalog. Keeping the
// domain map here lets the shared mark work for credentials and discovery too,
// while `logoUrl` remains available for provider-specific marks such as
// Outlook, Google Calendar, and Microsoft Teams.
const EXECUTOR_LOGO_DOMAINS = {
  anilist: "anilist.co",
  asana: "asana.com",
  axiom: "axiom.co",
  browserbase: "browserbase.com",
  browser_use: "browser-use.com",
  chrome: "chrome.com",
  cloudflare: "cloudflare.com",
  context7: "context7.com",
  deepwiki: "deepwiki.com",
  digitalocean: "digitalocean.com",
  exa: "exa.ai",
  figma: "figma.com",
  firecrawl: "firecrawl.dev",
  github: "github.com",
  gitlab: "gitlab.com",
  gmail: "gmail.com",
  google: "google.com",
  linear: "linear.app",
  microsoft: "microsoft.com",
  monday: "monday.com",
  neon: "neon.tech",
  notion: "notion.com",
  openai: "openai.com",
  openrouter: "openrouter.ai",
  posthog: "posthog.com",
  resend: "resend.com",
  sentry: "sentry.io",
  shopify: "shopify.com",
  slack: "slack.com",
  spotify: "spotify.com",
  stripe: "stripe.com",
  tavily: "tavily.com",
  tiktok_ads: "tiktok.com",
  twilio: "twilio.com",
  valtown: "val.town",
  vercel: "vercel.com",
  vimeo: "vimeo.com",
  youtube: "youtube.com",
  xai: "x.ai",
} satisfies Readonly<Record<string, string>>;

const SIZE_CLASSES = {
  sm: "h-8 w-8 rounded-lg",
  md: "h-10 w-10 rounded-xl",
  lg: "h-16 w-16 rounded-[20px]",
} as const;

const ICON_SIZE_CLASSES = {
  sm: "size-4",
  md: "size-5",
  lg: "size-7",
} as const;

function executorLogoUrl(domain: string): string {
  return `https://integrations.sh/logo/${encodeURIComponent(domain)}`;
}

function iconifySimpleIconUrl(slug: string, color: string): string {
  return `https://api.iconify.design/simple-icons/${slug}.svg?color=${encodeURIComponent(color)}`;
}

function normalizedBrandKey(brandKey: string | undefined, label: string): string {
  return (brandKey || label)
    .trim()
    .toLowerCase()
    .replace(/\s+/g, "_");
}

function monogram(label: string): string {
  const words = label.trim().split(/\s+/).filter(Boolean);
  if (words.length > 1) return `${words[0][0]}${words[1][0]}`.toUpperCase();
  return (words[0] ?? "?").slice(0, 2).toUpperCase();
}

function lookup<T>(catalog: Readonly<{ [key: string]: T }>, key: string): T | undefined {
  return Object.entries(catalog).find(([candidate]) => candidate === key)?.[1];
}

export function ConnectorBrandMark({
  brandKey,
  label,
  logoUrl,
  size = "md",
  className,
}: ConnectorBrandMarkProps) {
  const key = normalizedBrandKey(brandKey, label);
  const localIcon = lookup(LOCAL_BRAND_ICONS, key);
  const remoteSlug = lookup(SIMPLE_ICON_SLUGS, key);
  const executorDomain = lookup(EXECUTOR_LOGO_DOMAINS, key);
  const logoSources = [...new Set([
    logoUrl,
    executorDomain ? executorLogoUrl(executorDomain) : undefined,
    remoteSlug ? iconifySimpleIconUrl(remoteSlug, lookup(BRAND_COLORS, key) ?? "#a4acb8") : undefined,
  ].filter((value): value is string => Boolean(value)))];
  const logoSourceKey = logoSources.join("|");
  const [remoteState, setRemoteState] = useState<{
    key: string;
    sourceIndex: number;
    status: "loading" | "loaded" | "failed";
  }>({ key, sourceIndex: 0, status: "loading" });
  const brandColor = lookup(BRAND_COLORS, key) ?? "#a4acb8";
  const currentRemoteState = remoteState.key === key ? remoteState : { key, sourceIndex: 0, status: "loading" as const };
  const currentLogoUrl = logoSources[currentRemoteState.sourceIndex];
  const fallback = localIcon ? (
    <HugeiconsIcon icon={localIcon} className={ICON_SIZE_CLASSES[size]} strokeWidth={1.7} />
  ) : (
    <span className="font-mono text-[10px] font-semibold tracking-[-0.08em] text-current">{monogram(label)}</span>
  );

  useEffect(() => {
    setRemoteState({ key, sourceIndex: 0, status: "loading" });
  }, [key, logoSourceKey]);

  return (
    <span
      aria-hidden="true"
      className={cn(
        "relative inline-flex shrink-0 items-center justify-center overflow-hidden border border-white/[0.1] bg-white/[0.045] text-foreground/90",
        "shadow-[inset_0_1px_0_rgba(255,255,255,0.08)]",
        SIZE_CLASSES[size],
        className,
      )}
      style={{ color: brandColor }}
    >
      {currentLogoUrl && currentRemoteState.status !== "failed" ? (
        <>
          <span
            className={cn(
              "inline-flex items-center justify-center transition-opacity duration-200",
              currentRemoteState.status === "loaded" && "opacity-0",
            )}
          >
            {fallback}
          </span>
          <img
            key={currentLogoUrl}
            src={currentLogoUrl}
            alt=""
            width={64}
            height={64}
            className={cn(
              "pointer-events-none absolute inset-0 m-auto object-contain transition-opacity duration-200",
              ICON_SIZE_CLASSES[size],
              currentRemoteState.status === "loaded" ? "opacity-100" : "opacity-0",
            )}
            loading="lazy"
            decoding="async"
            onLoad={() => setRemoteState({ key, sourceIndex: currentRemoteState.sourceIndex, status: "loaded" })}
            onError={() => {
              const nextSourceIndex = currentRemoteState.sourceIndex + 1;
              setRemoteState({
                key,
                sourceIndex: nextSourceIndex,
                status: nextSourceIndex < logoSources.length ? "loading" : "failed",
              });
            }}
          />
        </>
      ) : (
        fallback
      )}
    </span>
  );
}
