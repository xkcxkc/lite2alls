using System;
using System.Globalization;
using System.Windows.Forms;

namespace Lite2alls.Core
{
    public static class ShortcutParser
    {
        public static byte[] KeysFor(string action)
        {
            if (string.IsNullOrWhiteSpace(action)) throw new FormatException("快捷键为空");
            string[] names = action.Split('+');
            byte[] keys = new byte[names.Length];
            for (int i = 0; i < names.Length; i++)
            {
                string name = names[i].Trim().ToUpperInvariant();
                switch (name)
                {
                    case "CTRL": keys[i] = 17; break;
                    case "SHIFT": keys[i] = 16; break;
                    case "ALT": keys[i] = 18; break;
                    case "ESC": keys[i] = 27; break;
                    case "WIN":
                    case "LWIN": keys[i] = 91; break;
                    case "RWIN": keys[i] = 92; break;
                    default:
                        Keys key;
                        if (!Enum.TryParse<Keys>(name, true, out key))
                            throw new FormatException("无法识别按键");
                        keys[i] = checked((byte)key);
                        break;
                }
            }
            return keys;
        }

        public static bool TryParseChromeMessage(string action, out uint msg, out int wParam)
        {
            msg = 0;
            wParam = 0;
            string[] parts = (action ?? "").Split((char[])null, StringSplitOptions.RemoveEmptyEntries);
            return parts.Length == 2 &&
                uint.TryParse(parts[0], NumberStyles.None, CultureInfo.InvariantCulture, out msg) &&
                int.TryParse(parts[1], NumberStyles.AllowLeadingSign, CultureInfo.InvariantCulture, out wParam);
        }

        public static bool ValidateAction(string actionType, string actionValue, string app)
        {
            switch (actionType)
            {
                case GestureActionType.ToggleLauncher:
                case GestureActionType.ToggleQuickSearch:
                case GestureActionType.OpenSettings:
                case GestureActionType.QuickPeekSelected: return true;
                case GestureActionType.LaunchApp: return !string.IsNullOrWhiteSpace(actionValue);
                case GestureActionType.Shortcut:
                    uint msg;
                    int param;
                    if (TryParseChromeMessage(actionValue, out msg, out param))
                        return string.Equals(app, "chrome.exe", StringComparison.OrdinalIgnoreCase);
                    try
                    {
                        byte[] keys = KeysFor(actionValue);
                        return actionValue.IndexOf(',') < 0 && Array.TrueForAll(keys, k => k != 0);
                    }
                    catch (FormatException) { return false; }
                    catch (OverflowException) { return false; }
                default: return false;
            }
        }
    }
}
