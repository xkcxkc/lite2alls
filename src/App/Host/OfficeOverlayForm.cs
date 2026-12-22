using System;
using System.Drawing;
using System.Windows.Forms;

namespace Lite2alls.App
{
    public sealed class OfficeOverlayForm : Form
    {
        private OfficePreviewHost preview;
        private int generation;

        public OfficeOverlayForm(Form owner)
        {
            if (owner == null) throw new ArgumentNullException("owner");
            Owner = owner;
            FormBorderStyle = FormBorderStyle.None;
            StartPosition = FormStartPosition.Manual;
            ShowInTaskbar = false;
            AutoScaleMode = AutoScaleMode.None;
            BackColor = Color.White;
        }

        protected override bool ShowWithoutActivation { get { return true; } }

        public OfficeResult ShowPreview(string path, Rectangle screenBounds)
        {
            Unload();
            int request = generation;
            OfficePreviewHost candidate = new OfficePreviewHost();
            try
            {
                if (screenBounds.Width <= 0 || screenBounds.Height <= 0)
                    throw new ArgumentException("预览区域尺寸无效。", "screenBounds");
                Bounds = screenBounds;
                Show();
                OfficeResult result = candidate.Preview(path, Handle, ClientRectangle);
                if (request != generation || IsDisposed)
                    return OfficeResult.Failure(new OperationCanceledException("该文件的预览已关闭。"));
                if (!result.Ok)
                {
                    Hide();
                    return result;
                }
                preview = candidate;
                candidate = null;
                return result;
            }
            catch (Exception ex)
            {
                if (request == generation && !IsDisposed) Hide();
                return OfficeResult.Failure(ex);
            }
            finally
            {
                if (candidate != null) candidate.Dispose();
            }
        }

        public OfficeResult MoveTo(Rectangle screenBounds)
        {
            if (IsDisposed || screenBounds.Width <= 0 || screenBounds.Height <= 0)
                return OfficeResult.Success();
            bool resized = Size != screenBounds.Size;
            Bounds = screenBounds;
            if (!resized || preview == null) return OfficeResult.Success();
            OfficeResult result = preview.Resize(ClientRectangle);
            if (!result.Ok) Unload();
            return result;
        }

        public void Unload()
        {
            generation++;
            var previous = preview;
            preview = null;
            if (!IsDisposed && Visible) Hide();
            if (previous != null) previous.Dispose();
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing) Unload();
            base.Dispose(disposing);
        }
    }
}
