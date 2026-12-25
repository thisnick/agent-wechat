import {
  BatteryLow,
  BellOff,
  BookOpen,
  Briefcase,
  Clock,
  Coffee,
  Compass,
  Dumbbell,
  Feather,
  type LucideIcon,
  Moon,
  Music,
  Smile,
  Sparkles,
  Sun,
  Users,
  Zap,
} from "lucide-react";

const STATUS_ICONS: Record<string, LucideIcon> = {
  "1000": Smile,
  "1001": Feather,
  "1002": Zap,
  "1003": BatteryLow,
  "1007": Moon,
  "1008": Music,
  "1010": Dumbbell,
  "1011": Coffee,
  "1012": Briefcase,
  "1018": Sun,
  "1019": Users,
  "1020": Compass,
  "1021": Clock,
  "1022": BookOpen,
  "1026": BellOff,
  userdefine: Sparkles,
};

/** Renders a local Lucide icon glyph for a WeChat personal text-status icon ID. */
export function StatusIconGlyph({ iconId, size = 16 }: { iconId: string; size?: number }) {
  const Glyph = STATUS_ICONS[iconId] ?? Sparkles;
  return <Glyph size={size} strokeWidth={1.85} aria-hidden="true" />;
}
