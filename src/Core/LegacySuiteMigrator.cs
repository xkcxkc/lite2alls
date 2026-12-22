using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Web.Script.Serialization;

namespace Lite2alls.Core
{
    public sealed class LegacyMigrationResult
    {
        public string Source;
        public int CategoriesAdded;
        public int AppsAdded;
        public int RulesAdded;
        public int IconsCopied;
        public bool PeekSettingsImported;
        public bool GlassSettingsImported;
        public string Message;
    }

    public static class LegacySuiteMigrator
    {
        private static readonly JavaScriptSerializer Json = new JavaScriptSerializer { MaxJsonLength = 32 * 1024 * 1024 };

        public static string DefaultRightDeskRoot()
        {
            return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "RightDesk");
        }

        public static string DefaultRightPeekRoot()
        {
            return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "RightPeek");
        }

        public static LegacyMigrationResult ImportRightDesk(string sourceRoot, AppState target, IconCacheStore targetIcons, bool overwrite)
        {
            if (target == null) throw new ArgumentNullException("target");
            string root = string.IsNullOrWhiteSpace(sourceRoot) ? DefaultRightDeskRoot() : sourceRoot;
            string configPath = Path.Combine(root, "config.json");
            if (!File.Exists(configPath))
                throw new FileNotFoundException("未找到 RightDesk 配置文件", configPath);

            string raw = File.ReadAllText(configPath, Encoding.UTF8);
            AppState legacy = Json.Deserialize<AppState>(raw);
            if (legacy == null) throw new InvalidDataException("RightDesk 配置内容为空");
            legacy.Normalize();

            var result = new LegacyMigrationResult { Source = "RightDesk" };
            string legacyIcons = Path.Combine(root, "icons");

            if (overwrite)
            {
                target.Launcher.Categories.Clear();
                target.Gesture.Rules.Clear();
                target.Gesture.Templates.Clear();
            }

            foreach (CategoryItem cat in legacy.Launcher.Categories)
            {
                CategoryItem dest = target.Launcher.Categories.Find(c =>
                    string.Equals(c.Name, cat.Name, StringComparison.OrdinalIgnoreCase));
                if (dest == null)
                {
                    dest = new CategoryItem { Name = cat.Name, IconKey = cat.IconKey, Color = cat.Color };
                    target.Launcher.Categories.Add(dest);
                    result.CategoriesAdded++;
                }
                foreach (AppEntry item in cat.Items)
                {
                    bool exists = dest.Items.Exists(a =>
                        string.Equals(a.TargetPath, item.TargetPath, StringComparison.OrdinalIgnoreCase) &&
                        string.Equals(a.Arguments ?? "", item.Arguments ?? "", StringComparison.OrdinalIgnoreCase));
                    if (exists && !overwrite) continue;

                    string iconHash = item.IconHash;
                    if (!string.IsNullOrWhiteSpace(iconHash) && targetIcons != null && Directory.Exists(legacyIcons))
                    {
                        string srcPng = Path.Combine(legacyIcons, iconHash + ".png");
                        if (File.Exists(srcPng))
                        {
                            try
                            {
                                byte[] bytes = File.ReadAllBytes(srcPng);
                                if (IconCacheStore.IsPng(bytes))
                                {
                                    iconHash = targetIcons.SavePng(bytes);
                                    result.IconsCopied++;
                                }
                            }
                            catch (Exception) { }
                        }
                    }

                    dest.Items.Add(new AppEntry
                    {
                        Name = item.Name,
                        TargetPath = item.TargetPath,
                        LnkPath = item.LnkPath,
                        Arguments = item.Arguments,
                        WorkingDirectory = item.WorkingDirectory,
                        IconHash = iconHash,
                        SourceKey = item.SourceKey,
                        RunAsAdmin = item.RunAsAdmin,
                        LaunchCount = item.LaunchCount,
                        LastLaunchedUtc = item.LastLaunchedUtc
                    });
                    result.AppsAdded++;
                }
            }

            foreach (GestureTemplate tpl in legacy.Gesture.Templates)
            {
                if (!target.Gesture.Templates.Exists(t => t.Sign == tpl.Sign))
                    target.Gesture.Templates.Add(tpl);
            }
            foreach (GestureRule rule in legacy.Gesture.Rules)
            {
                bool exists = target.Gesture.Rules.Exists(r =>
                    r.Sign == rule.Sign && string.Equals(r.App, rule.App, StringComparison.OrdinalIgnoreCase));
                if (!exists || overwrite)
                {
                    if (exists)
                        target.Gesture.Rules.RemoveAll(r =>
                            r.Sign == rule.Sign && string.Equals(r.App, rule.App, StringComparison.OrdinalIgnoreCase));
                    target.Gesture.Rules.Add(rule);
                    result.RulesAdded++;
                }
            }

            if (overwrite && legacy.Glass != null)
            {
                target.Glass.MaterialMode = legacy.Glass.MaterialMode;
                target.Glass.Appearance = legacy.Glass.Appearance;
                target.Glass.BlurRadius = legacy.Glass.BlurRadius;
                target.Glass.CornerRadius = legacy.Glass.CornerRadius;
                target.Glass.RefractionStrength = legacy.Glass.RefractionStrength;
                target.Glass.DispersionStrength = legacy.Glass.DispersionStrength;
                target.Glass.TintOpacity = legacy.Glass.TintOpacity;
                result.GlassSettingsImported = true;
            }

            if (!target.ImportedSources.Contains("RightDesk")) target.ImportedSources.Add("RightDesk");
            target.Normalize();
            result.Message = string.Format("已从 RightDesk 导入 {0} 个分类、{1} 个应用、{2} 条手势、{3} 个图标。",
                result.CategoriesAdded, result.AppsAdded, result.RulesAdded, result.IconsCopied);
            return result;
        }

        private sealed class LegacyPeekConfig
        {
            public bool Enabled = true;
            public string TriggerHotkey = "Space";
            public string WordPreviewMode = "fast";
            public bool CloseOnBlur = true;
            public bool PinByDefault = false;
            public bool EnableArrowNavigation = true;
            public bool AutoSizeByContent = true;
            public bool HtmlDefaultRendered = true;
            public int MaxTextPreviewBytes = 524288;
            public GlassSettings Glass = null;
        }

        public static LegacyMigrationResult ImportRightPeek(string sourceRoot, AppState target, bool overwriteGlass)
        {
            if (target == null) throw new ArgumentNullException("target");
            string root = string.IsNullOrWhiteSpace(sourceRoot) ? DefaultRightPeekRoot() : sourceRoot;
            string configPath = Path.Combine(root, "config.json");
            if (!File.Exists(configPath))
                throw new FileNotFoundException("未找到 RightPeek 配置文件", configPath);

            string raw = File.ReadAllText(configPath, Encoding.UTF8);
            LegacyPeekConfig legacy = Json.Deserialize<LegacyPeekConfig>(raw);
            if (legacy == null) throw new InvalidDataException("RightPeek 配置内容为空");

            target.Peek.Enabled = legacy.Enabled;
            target.Peek.TriggerHotkey = legacy.TriggerHotkey;
            target.Peek.WordPreviewMode = legacy.WordPreviewMode;
            target.Peek.CloseOnBlur = legacy.CloseOnBlur;
            target.Peek.PinByDefault = legacy.PinByDefault;
            target.Peek.EnableArrowNavigation = legacy.EnableArrowNavigation;
            target.Peek.AutoSizeByContent = legacy.AutoSizeByContent;
            target.Peek.HtmlDefaultRendered = legacy.HtmlDefaultRendered;
            target.Peek.MaxTextPreviewBytes = legacy.MaxTextPreviewBytes;

            var result = new LegacyMigrationResult { Source = "RightPeek", PeekSettingsImported = true };
            if (overwriteGlass && legacy.Glass != null)
            {
                target.Glass.MaterialMode = legacy.Glass.MaterialMode;
                target.Glass.Appearance = legacy.Glass.Appearance;
                target.Glass.BlurRadius = legacy.Glass.BlurRadius;
                target.Glass.CornerRadius = legacy.Glass.CornerRadius;
                target.Glass.RefractionStrength = legacy.Glass.RefractionStrength;
                target.Glass.DispersionStrength = legacy.Glass.DispersionStrength;
                target.Glass.TintOpacity = legacy.Glass.TintOpacity;
                target.Glass.PeekWidth = legacy.Glass.WindowWidth;
                target.Glass.PeekHeight = legacy.Glass.WindowHeight;
                result.GlassSettingsImported = true;
            }
            if (!target.ImportedSources.Contains("RightPeek")) target.ImportedSources.Add("RightPeek");
            target.Normalize();
            result.Message = "已从 RightPeek 导入快览偏好设置" + (result.GlassSettingsImported ? "及玻璃外观参数。" : "。");
            return result;
        }
    }
}
