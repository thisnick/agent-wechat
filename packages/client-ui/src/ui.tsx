import {
  ArrowLeftRight,
  ArrowUpRight,
  AtSign,
  Bell,
  BellOff,
  Bookmark,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  CircleAlert,
  CircleQuestionMark,
  Clock,
  CloudDownload,
  Copy,
  Download,
  Ellipsis,
  Eye,
  EyeOff,
  FileText,
  Focus,
  Folder,
  FolderOutput,
  Forward,
  Image,
  ImageOff,
  ImagePlus,
  Info,
  KeyRound,
  Languages,
  Leaf,
  ListOrdered,
  Lock,
  LogOut,
  type LucideIcon,
  Mail,
  MailOpen,
  MapPin,
  Maximize2,
  MessageCircleMore,
  MessageSquare,
  MessageSquareX,
  Mic,
  MicOff,
  Minimize2,
  Newspaper,
  PanelRight,
  Paperclip,
  Pause,
  Phone,
  PhoneIncoming,
  PhoneOff,
  PictureInPicture2,
  Pin,
  PinOff,
  Play,
  Plus,
  QrCode,
  Quote,
  RefreshCw,
  Reply,
  Search,
  Send,
  Server,
  Settings,
  SlidersHorizontal,
  Smile,
  Sun,
  Trash2,
  User,
  UserPlus,
  Users,
  Video,
  VideoOff,
  Volume2,
  VolumeX,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import type { ReactNode } from "react";
import { languages, t, useLanguage, type LanguagePreference } from "./i18n.ts";
import { CloseButton, IconButton } from "./primitives/icon-button.tsx";
import { ProgressRing } from "./primitives/progress-ring.tsx";

export { CloseButton, IconButton, ProgressRing };

/** Custom WeChat Moments camera-aperture mark kept outside Lucide so the Moments nav icon stays recognizable. */
const MOMENTS_ICON_PATH =
  "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0ZM14.08 8.4l5.17 8.95M9.92 8.4h10.33M7.84 12l5.17-8.95M9.92 15.6l-5.17-8.95M14.08 15.6H3.75M16.16 12l-5.17 8.95";

export const LUCIDE_ICONS = {
  chat: MessageCircleMore,
  people: Users,
  search: Search,
  plus: Plus,
  more: Ellipsis,
  panel: PanelRight,
  bell: Bell,
  check: Check,
  chevron: ChevronRight,
  down: ChevronDown,
  back: ChevronLeft,
  close: X,
  attach: Paperclip,
  smile: Smile,
  image: Image,
  "image-off": ImageOff,
  "image-plus": ImagePlus,
  mail: Mail,
  "mail-open": MailOpen,
  send: Send,
  file: FileText,
  download: Download,
  quote: Quote,
  reply: Reply,
  play: Play,
  pause: Pause,
  logout: LogOut,
  leaf: Leaf,
  refresh: RefreshCw,
  sun: Sun,
  server: Server,
  help: CircleQuestionMark,
  settings: Settings,
  recall: MessageSquareX,
  "zoom-in": ZoomIn,
  "zoom-out": ZoomOut,
  "reset-zoom": Focus,
  "cloud-download": CloudDownload,
  "bell-off": BellOff,
  unpin: PinOff,
  pin: Pin,
  mention: AtSign,
  info: Info,
  alert: CircleAlert,
  phone: Phone,
  "phone-off": PhoneOff,
  "phone-incoming": PhoneIncoming,
  video: Video,
  "video-off": VideoOff,
  mic: Mic,
  "mic-off": MicOff,
  volume: Volume2,
  "volume-off": VolumeX,
  maximize: Maximize2,
  minimize: Minimize2,
  pip: PictureInPicture2,
  "user-plus": UserPlus,
  user: User,
  "switch-account": ArrowLeftRight,
  sliders: SlidersHorizontal,
  "message-square": MessageSquare,
  eye: Eye,
  "eye-off": EyeOff,
  forward: Forward,
  key: KeyRound,
  languages: Languages,
  lock: Lock,
  "list-ordered": ListOrdered,
  "map-pin": MapPin,
  "qr-code": QrCode,
  copy: Copy,
  clock: Clock,
  folder: Folder,
  "folder-output": FolderOutput,
  bookmark: Bookmark,
  "official-accounts": Newspaper,
  trash: Trash2,
  external: ArrowUpRight,
} as const satisfies Record<string, LucideIcon>;

export type IconName = keyof typeof LUCIDE_ICONS | "moments";

export function Icon({ name, className }: { name: IconName; className?: string }) {
  const iconClass = className ? `icon ${className}` : "icon";
  if (name === "moments") {
    return (
      <svg
        className={iconClass}
        aria-hidden="true"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth={1.7}
        strokeLinecap="round"
        strokeLinejoin="round"
      >
        <path d={MOMENTS_ICON_PATH} />
      </svg>
    );
  }
  const Component = Object.hasOwn(LUCIDE_ICONS, name) ? LUCIDE_ICONS[name] : LUCIDE_ICONS.chat;
  return <Component className={iconClass} aria-hidden="true" strokeWidth={1.7} />;
}
/**
 * A notice that can carry the action that resolves it. Its parts follow
 * shadcn/ui's Alert: `NoticeTitle`, `NoticeDescription` and `NoticeAction`, in
 * any combination. The action sits to the right when the notice is wide enough
 * and moves under the text when it is not. `tone="error"` is for problems; the
 * default tone is neutral. Errors are announced as alerts, the rest as status.
 */
export function Notice({ tone = "neutral", children }: { tone?: "neutral" | "error"; children: ReactNode }) {
  return (
    <div className={`notice notice-${tone}`} role={tone === "error" ? "alert" : "status"}>
      <Icon name={tone === "error" ? "alert" : "info"} />
      {children}
    </div>
  );
}
export function NoticeTitle({ children }: { children: ReactNode }) {
  return <p className="notice-title">{children}</p>;
}
export function NoticeDescription({ children }: { children: ReactNode }) {
  return <div className="notice-description">{children}</div>;
}
export function NoticeAction({ children }: { children: ReactNode }) {
  return <div className="notice-action">{children}</div>;
}
export function ErrorNotice({ children }: { children: ReactNode }) {
  return (
    <div className="connection-error" role="alert">
      <Icon name="help" />
      <span>{children}</span>
    </div>
  );
}
export function Logo() {
  return (
    <svg viewBox="0 0 32 32" aria-hidden="true">
      <path
        d="M6 7h17a4 4 0 0 1 4 4v9a4 4 0 0 1-4 4h-9l-6 4v-4H6a4 4 0 0 1-4-4v-9a4 4 0 0 1 4-4Z"
        fill="none"
        stroke="currentColor"
        strokeWidth="2.3"
        strokeLinejoin="round"
      />
      <path d="m10 13-3 3 3 3m8-6 3 3-3 3m-3-7-2 9" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}
export function Avatar({ name, src, ref }: { name: string; src?: string; ref?: import("react").Ref<HTMLSpanElement> }) {
  return (
    <span className="avatar" ref={ref}>
      {src ? (
        <img src={src} alt="" />
      ) : (
        name
          .replace(/^sim_/, "")
          .split(/[ _-]+/)
          .map((n) => n[0])
          .join("")
          .slice(0, 2)
          .toUpperCase()
      )}
    </span>
  );
}
export function Button({
  icon,
  label,
  onClick,
  className = "",
  disabled = false,
  title = label,
}: {
  icon: IconName;
  label: string;
  onClick: () => void;
  className?: string;
  disabled?: boolean;
  title?: string;
}) {
  return <IconButton icon={icon} label={label} title={title} onClick={onClick} className={className} disabled={disabled} />;
}
function AppIllustration() {
  return (
    <svg className="app-illustration" viewBox="0 0 460 282" width="460" height="282" aria-hidden="true">
      <defs>
        <clipPath id="illustration-frame">
          <rect width="460" height="282" rx="12" />
        </clipPath>
      </defs>
      <g clipPath="url(#illustration-frame)">
        <rect width="460" height="282" fill="#343537" />
        <path d="M0 30h460" stroke="#ffffff10" />
        {[15, 26, 37].map((x) => (
          <circle key={x} cx={x} cy="15" r="3" fill="#666865" />
        ))}
        <rect y="31" width="40" height="251" fill="#2c2d2f" />
        <g fill="none" stroke="#a5a7a4" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round">
          <path d="M12 46h16v11H20l-5 4v-4h-3z" stroke="#e8e8e3" />
          <path d="m17 49-2 2 2 2m5-4 2 2-2 2" />
          <path d="M13 85a7 7 0 1 1 3 6l-4 2 1-5z" />
          <circle cx="20" cy="119" r="4" />
          <path d="M13 134v-4a7 7 0 0 1 14 0v4" />
        </g>
        <rect x="9" y="248" width="22" height="22" rx="7" fill="#666861" />
        <text x="20" y="262" textAnchor="middle" fill="#e4e5df" fontSize="8">
          AW
        </text>
        <text x="53" y="52" fill="#e6e7e1" fontSize="10" fontWeight="550">
          {t("main.messages")}
        </text>
        <path d="M145 45v9m-4-4h8" stroke="#a3a5a0" />
        <path d="M164 31v251" stroke="#ffffff0c" />
        {["MC", "DP", "SL", "LZ"].map((label, i) => (
          <g key={label} transform={`translate(47 ${66 + i * 44})`}>
            {i === 0 && <rect width="110" height="41" rx="6" fill="#484a47" />}
            <rect x="6" y="9" width="24" height="24" rx="7" fill="#62645e" />
            <text x="18" y="24" textAnchor="middle" fontSize="8" fill="#e3e4de">
              {label}
            </text>
            <rect x="38" y="15" width="38" height="4" rx="2" fill="#a2a49d" />
            <rect x="38" y="25" width="46" height="3" rx="1.5" fill="#666861" />
          </g>
        ))}
        <rect x="165" y="31" width="295" height="251" fill="#3b3c3e" />
        <rect x="175" y="42" width="20" height="20" rx="6" fill="#62645e" />
        <text x="185" y="55" textAnchor="middle" fontSize="7" fill="#e3e4de">
          MC
        </text>
        <rect x="203" y="49" width="48" height="4" rx="2" fill="#c4c6bd" />
        {[429, 435, 441].map((x) => (
          <circle key={x} cx={x} cy="51" r="1.2" fill="#a4a69d" />
        ))}
        <path d="M165 72h295" stroke="#ffffff0c" />
        <rect x="177" y="86" width="84" height="37" rx="7" fill="#52544e" />
        <path d="M188 98h61m-61 9h40" stroke="#a4a79a" strokeWidth="3" strokeLinecap="round" />
        <rect x="364" y="133" width="84" height="27" rx="7" fill="var(--accent)" />
        <path d="M375 146h61" stroke="#f7dfcc" strokeWidth="3" strokeLinecap="round" />
        <rect x="177" y="170" width="65" height="45" rx="7" fill="#55574f" />
        <g transform="translate(199 182)" fill="none" stroke="#b4b7a8" strokeWidth="1.5">
          <rect width="20" height="17" rx="2" />
          <circle cx="6" cy="5" r="1.5" />
          <path d="m2 15 5-5 3 3 4-6 4 8" />
        </g>
        <rect x="398" y="225" width="50" height="21" rx="7" fill="var(--accent)" />
        <path d="M409 236h28" stroke="#f7dfcc" strokeWidth="3" strokeLinecap="round" />
        <path d="M175 253h274" stroke="#ffffff10" />
        <path d="m184 261-4 4a3 3 0 0 0 4 4l5-5a2 2 0 0 0-3-3l-4 4" fill="none" stroke="#a8ab9e" strokeWidth="1.2" />
        <rect x="196" y="264" width="50" height="4" rx="2" fill="#666960" />
        <rect x="424" y="258" width="24" height="18" rx="4" fill="var(--accent)" />
        <path d="m430 266 11-4-3 10-3-5z" fill="none" stroke="#fff" strokeWidth="1" />
      </g>
      <rect x=".5" y=".5" width="459" height="281" rx="11.5" fill="none" stroke="#ffffff1c" />
    </svg>
  );
}
export function Story() {
  return (
    <aside className="onboarding-story">
      <a className="wordmark" href="https://github.com/thisnick/agent-wechat" target="_blank" rel="noreferrer">
        <span className="brand-symbol">
          <Logo />
        </span>
        <span>AgentWechat</span>
      </a>
      <div className="story-content">
        <p className="product-description">{t("ui.chatShareFilesManageWechat")}</p>
        <div className="illustration-viewport">
          <AppIllustration />
        </div>
      </div>
      <nav className="project-links" aria-label={t("ui.projectLinks")}>
        {[
          ["GitHub", "https://github.com/thisnick/agent-wechat"],
          [t("ui.docs"), "https://thisnick.github.io/agent-wechat/"],
        ].map(([label, url]) => (
          <a key={url} href={url} target="_blank" rel="noreferrer">
            {label}
            <ArrowUpRight aria-hidden="true" strokeWidth={2} />
          </a>
        ))}
      </nav>
    </aside>
  );
}
/** Chooses the UI language; "System" follows the operating system or browser. */
export function LanguageSelect({ id, className, label }: { id?: string; className?: string; label?: string }) {
  const [preference, setPreference] = useLanguage();
  return (
    <select id={id} className={className} aria-label={label} value={preference} onChange={(event) => setPreference(event.target.value as LanguagePreference)}>
      <option value="system">{t("ui.languageSystem")}</option>
      {languages.map((language) => (
        <option key={language.tag} value={language.tag} lang={language.tag}>
          {language.name}
        </option>
      ))}
    </select>
  );
}

export function Welcome({ children, simulator, topActions }: { children: ReactNode; simulator: boolean; topActions?: ReactNode }) {
  return (
    <main className="onboarding-shell">
      <Story />
      <section className="onboarding-main">
        <header className="onboarding-top">
          {simulator ? <span className="demo-tag">{t("ui.simulator")}</span> : topActions ? <span /> : null}
          {topActions}
        </header>
        <div className="onboarding-center">{children}</div>
        <footer className="onboarding-footer">
          <span className="connection-location">
            <i />
            {simulator ? t("ui.agentWechatHubDeviceSynthetic") : "agent-wechat hub"}
          </span>
          <LanguageSelect className="locale-switch" label={t("ui.language")} />
        </footer>
      </section>
    </main>
  );
}
