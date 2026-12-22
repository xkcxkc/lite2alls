using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Text;
using System.Web.Script.Serialization;

namespace Lite2alls.Core
{
    public static class RightInkMigrator
    {
        public sealed class LegacyRule
        {
            public string App { get; set; }
            public string Sign { get; set; }
            public string Name { get; set; }
            public string Action { get; set; }
            public string ActionValue { get; set; }
        }

        public sealed class LegacyConfig
        {
            public List<LegacyRule> Rules { get; set; }
            public List<GestureTemplate> Templates { get; set; }
        }

        public static void ImportIntoState(string path, AppState state, bool overwriteExisting = false)
        {
            using (FileStream file = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
            {
                if (string.Equals(Path.GetExtension(path), ".zip", StringComparison.OrdinalIgnoreCase))
                    ImportZip(file, state, overwriteExisting);
                else ImportJson(file, state, overwriteExisting);
            }
        }

        public static void ImportZip(Stream stream, AppState state, bool overwriteExisting = false)
        {
            using (ZipArchive zip = new ZipArchive(stream, ZipArchiveMode.Read, true))
            {
                foreach (ZipArchiveEntry entry in zip.Entries)
                {
                    if (!string.Equals(entry.Name, "RightInk.json", StringComparison.OrdinalIgnoreCase)) continue;
                    if (entry.Length > 67108864) throw new InvalidDataException("配置过大");
                    using (Stream json = entry.Open()) ImportJson(json, state, overwriteExisting);
                    return;
                }
            }
            throw new InvalidDataException("找不到 RightInk.json");
        }

        public static void ImportJson(Stream stream, AppState state, bool overwriteExisting = false)
        {
            JavaScriptSerializer serializer = new JavaScriptSerializer { MaxJsonLength = 67108864 };
            LegacyConfig source;
            using (StreamReader reader = new StreamReader(stream, Encoding.UTF8, true, 4096, true))
                source = serializer.Deserialize<LegacyConfig>(reader.ReadToEnd());
            if (source == null || (source.Rules == null && source.Templates == null))
                throw new InvalidDataException("无法识别手势配置");
            state.Normalize();
            GestureSettings dest = state.Gesture;
            foreach (GestureTemplate t in source.Templates ?? new List<GestureTemplate>())
            {
                if (t == null || !t.IsValid()) continue;
                int index = dest.Templates.FindIndex(item => item.Sign == t.Sign);
                if (index < 0) dest.Templates.Add(t);
                else if (overwriteExisting) dest.Templates[index] = t;
            }
            foreach (LegacyRule old in source.Rules ?? new List<LegacyRule>())
            {
                if (old == null || string.IsNullOrWhiteSpace(old.Sign)) continue;
                string value = (old.Action ?? old.ActionValue ?? "").Trim();
                GestureRule rule = new GestureRule
                {
                    App = string.IsNullOrWhiteSpace(old.App) ? "*" : old.App.Trim(),
                    Name = old.Name, Sign = old.Sign, ActionValue = value
                };
                if (value.Equals("Settings", StringComparison.OrdinalIgnoreCase))
                    rule.ActionType = GestureActionType.OpenSettings;
                else if (value.Equals("ALT+Z", StringComparison.OrdinalIgnoreCase) || old.Name == "面板")
                    rule.ActionType = GestureActionType.ToggleLauncher;
                int index = dest.Rules.FindIndex(r => r.Sign == rule.Sign &&
                    string.Equals(r.App, rule.App, StringComparison.OrdinalIgnoreCase));
                if (index < 0) dest.Rules.Add(rule);
                else if (overwriteExisting)
                {
                    rule.Id = dest.Rules[index].Id;
                    dest.Rules[index] = rule;
                }
            }
            if (!state.ImportedSources.Contains("RightInk")) state.ImportedSources.Add("RightInk");
        }
    }
}
