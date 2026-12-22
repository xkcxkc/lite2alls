using System;
using System.Collections.Generic;
using System.Windows.Forms;

namespace Lite2alls.Core
{
    public sealed class HotkeySpec
    {
        public int VirtualKey { get; private set; }
        public bool Ctrl { get; private set; }
        public bool Alt { get; private set; }
        public bool Shift { get; private set; }
        public bool Win { get; private set; }
        public string DisplayLabel { get; private set; }

        private HotkeySpec() { }

        public bool Matches(int vk, bool ctrl, bool alt, bool shift, bool win)
        {
            return vk == VirtualKey && Ctrl == ctrl && Alt == alt && Shift == shift && Win == win;
        }

        private static bool ParseKey(string token, out Keys key)
        {
            key = Keys.None;
            if (token.Length == 1 && token[0] >= '0' && token[0] <= '9') token = "D" + token;
            if (token.Equals("Backspace", StringComparison.OrdinalIgnoreCase)) token = "Back";
            if (token.Equals("Esc", StringComparison.OrdinalIgnoreCase)) token = "Escape";
            // Enum.TryParse 也接受数字和逗号分隔的位标志，先限定为单个键名。
            if (token.Length == 0 || !char.IsLetter(token[0]) || token.Contains(",") ||
                !Enum.TryParse(token, true, out key) || !Enum.IsDefined(typeof(Keys), key)) return false;
            int vk = (int)key;
            return vk >= 8 && vk <= 254 && !(vk >= 16 && vk <= 18) &&
                !(vk >= 160 && vk <= 165) && key != Keys.LWin && key != Keys.RWin;
        }

        public static bool TryParse(string raw, out HotkeySpec spec, out string error)
        {
            spec = null;
            error = "需要一个有效的主键，修饰键不可重复";
            if (string.IsNullOrWhiteSpace(raw)) return false;
            HotkeySpec parsed = new HotkeySpec();
            Keys key = Keys.None;
            foreach (string part in raw.Split('+'))
            {
                string token = part.Trim();
                switch (token.ToLowerInvariant())
                {
                    case "ctrl": case "control":
                        if (parsed.Ctrl) return false;
                        parsed.Ctrl = true;
                        break;
                    case "alt":
                        if (parsed.Alt) return false;
                        parsed.Alt = true;
                        break;
                    case "shift":
                        if (parsed.Shift) return false;
                        parsed.Shift = true;
                        break;
                    case "win": case "windows":
                        if (parsed.Win) return false;
                        parsed.Win = true;
                        break;
                    default:
                        if (key != Keys.None || !ParseKey(token, out key)) return false;
                        break;
                }
            }
            if (key == Keys.None) return false;
            if (!parsed.Ctrl && !parsed.Alt && !parsed.Win && key != Keys.Space &&
                (key < Keys.F1 || key > Keys.F12))
            {
                error = "该按键需要搭配 Ctrl、Alt 或 Win";
                return false;
            }
            parsed.VirtualKey = (int)key;
            List<string> parts = new List<string>();
            if (parsed.Ctrl) parts.Add("Ctrl");
            if (parsed.Alt) parts.Add("Alt");
            if (parsed.Shift) parts.Add("Shift");
            if (parsed.Win) parts.Add("Win");
            parts.Add(key >= Keys.D0 && key <= Keys.D9 ? ((char)key).ToString() :
                key == Keys.Back ? "Backspace" : key == Keys.Enter ? "Enter" : key.ToString());
            parsed.DisplayLabel = string.Join(" + ", parts);
            spec = parsed;
            error = null;
            return true;
        }
    }
}
