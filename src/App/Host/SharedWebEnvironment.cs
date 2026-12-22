using System;
using System.IO;
using System.Threading.Tasks;
using Microsoft.Web.WebView2.Core;
using Lite2alls.Core;

namespace Lite2alls.App
{
    internal sealed class SharedWebEnvironment
    {
        private readonly string userDataFolder;
        private readonly object gate = new object();
        private Task<CoreWebView2Environment> pending;

        internal SharedWebEnvironment(AppPaths paths)
        {
            userDataFolder = Path.Combine(paths.Root, "webview2");
        }

        internal Task<CoreWebView2Environment> GetAsync()
        {
            lock (gate)
            {
                if (pending == null)
                {
                    Directory.CreateDirectory(userDataFolder);
                    pending = CoreWebView2Environment.CreateAsync(null, userDataFolder, null);
                }
                return pending;
            }
        }
    }
}
