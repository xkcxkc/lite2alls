using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.IO.Pipes;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
using System.Threading;
using System.Threading.Tasks;

namespace Lite2alls.App
{
    public sealed class SingleInstanceIpc : IDisposable
    {
        private readonly Mutex lifetime;
        private readonly string pipeName;
        private readonly SecurityIdentifier user;
        private readonly object gate = new object();
        private NamedPipeServerStream listener;
        private volatile bool disposed;
        private bool started;

        public bool IsPrimary { get; private set; }

        public SingleInstanceIpc() : this("") { }

        internal SingleInstanceIpc(string testSuffix)
        {
            using (WindowsIdentity identity = WindowsIdentity.GetCurrent()) user = identity.User;
            using (Process process = Process.GetCurrentProcess()) pipeName = "Lite2alls.IPC." + process.SessionId + testSuffix;
            bool created;
            lifetime = new Mutex(false, @"Local\Lite2alls.v1." + user.Value + testSuffix, out created);
            IsPrimary = created;
            if (!created) lifetime.Dispose();
        }

        private NamedPipeServerStream CreateServer()
        {
            PipeSecurity acl = new PipeSecurity();
            acl.SetAccessRuleProtection(true, false);
            acl.AddAccessRule(new PipeAccessRule(new SecurityIdentifier(WellKnownSidType.NetworkSid, null),
                PipeAccessRights.FullControl, AccessControlType.Deny));
            acl.AddAccessRule(new PipeAccessRule(user, PipeAccessRights.FullControl, AccessControlType.Allow));
            return new NamedPipeServerStream(pipeName, PipeDirection.InOut, 1, PipeTransmissionMode.Message,
                PipeOptions.Asynchronous, 4096, 4096, acl);
        }

        public static bool ValidArgs(string[] args)
        {
            if (args == null || args.Length == 0) return false;
            string cmd = args[0];
            if (cmd == "--preview") return args.Length == 2 && !string.IsNullOrWhiteSpace(args[1]);
            return args.Length == 1 && (cmd == "--show" || cmd == "--background" || cmd == "--exit" ||
                cmd == "--settings" || cmd == "--peek-settings" || cmd == "--toggle" ||
                cmd == "--search" || cmd == "--search-settings");
        }

        public void Start(Action<string[]> receive)
        {
            if (receive == null) throw new ArgumentNullException("receive");
            lock (gate)
            {
                if (disposed) throw new ObjectDisposedException("SingleInstanceIpc");
                if (!IsPrimary || started) return;
                listener = CreateServer();
                started = true;
                Task.Run(() => Listen(receive));
            }
        }

        public bool Send(string[] args)
        {
            if (disposed || !ValidArgs(args)) return false;
            try
            {
                using (var client = new NamedPipeClientStream(".", pipeName, PipeDirection.InOut,
                    PipeOptions.Asynchronous, TokenImpersonationLevel.Identification))
                {
                    client.Connect(2000);
                    string payload = string.Join("\n", args);
                    byte[] message = Encoding.UTF8.GetBytes(payload);
                    client.Write(message, 0, message.Length);
                    byte[] ack = new byte[1];
                    Task<int> read = client.ReadAsync(ack, 0, 1);
                    return read.Wait(2500) && read.Result == 1 && ack[0] == 1;
                }
            }
            catch (TimeoutException) { return false; }
            catch (AggregateException) { return false; }
            catch (IOException) { return false; }
            catch (UnauthorizedAccessException) { return false; }
        }

        private async Task Listen(Action<string[]> receive)
        {
            while (!disposed)
            {
                bool retry = false;
                try
                {
                    NamedPipeServerStream server;
                    lock (gate)
                    {
                        if (disposed) return;
                        if (listener == null) listener = CreateServer();
                        server = listener;
                    }
                    string[] args = null;
                    using (server)
                    {
                        await Task.Factory.FromAsync(server.BeginWaitForConnection, server.EndWaitForConnection,
                            null).ConfigureAwait(false);
                        byte[] buffer = new byte[4096];
                        Task<int> read = server.ReadAsync(buffer, 0, buffer.Length);
                        if (await Task.WhenAny(read, Task.Delay(1500)).ConfigureAwait(false) != read)
                        {
                            server.Dispose();
                            await read.ConfigureAwait(false);
                            continue;
                        }
                        int count = await read.ConfigureAwait(false);
                        if (count > 0 && server.IsMessageComplete)
                        {
                            string raw = Encoding.UTF8.GetString(buffer, 0, count);
                            args = raw.Split('\n');
                        }
                        if (!disposed && ValidArgs(args))
                        {
                            receive(args);
                            server.WriteByte(1);
                        }
                    }
                }
                catch (Exception ex)
                {
                    if (disposed) return;
                    Trace.TraceWarning("Lite2alls 管道消息处理失败 " + ex.Message);
                    retry = true;
                }
                finally
                {
                    lock (gate) listener = null;
                }
                if (retry) await Task.Delay(100).ConfigureAwait(false);
            }
        }

        public static Task<string[]> DetectConflictingProcesses()
        {
            return Task.Run(() =>
            {
                int session;
                using (Process current = Process.GetCurrentProcess()) session = current.SessionId;
                List<string> matches = new List<string>();
                foreach (string name in new[] { "RightInk", "MouseInc", "GeekDesk", "RightDesk", "RightPeek" })
                {
                    try
                    {
                        bool found = false;
                        foreach (Process process in Process.GetProcessesByName(name))
                        {
                            using (process)
                            {
                                try { if (!found && process.SessionId == session) found = true; }
                                catch (InvalidOperationException) { }
                                catch (System.ComponentModel.Win32Exception) { }
                            }
                        }
                        if (found) matches.Add(name);
                    }
                    catch (InvalidOperationException) { }
                    catch (System.ComponentModel.Win32Exception) { }
                }
                return matches.ToArray();
            });
        }

        public void Dispose()
        {
            lock (gate)
            {
                if (disposed) return;
                disposed = true;
                if (listener != null) listener.Dispose();
                if (IsPrimary) lifetime.Dispose();
            }
        }
    }
}
