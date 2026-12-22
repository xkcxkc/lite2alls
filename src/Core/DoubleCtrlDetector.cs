namespace Lite2alls.Core
{
    // 钩子线程和鼠标线程共享，锁内仅更新按键状态。
    public sealed class DoubleCtrlDetector
    {
        private readonly object gate = new object();
        private readonly System.Collections.Generic.HashSet<int> otherKeys = new System.Collections.Generic.HashSet<int>();
        private int held;
        private bool dirty;
        private long downAt, firstTapUpAtMs = -1, blockedUntil;

        public void Reset()
        {
            lock (gate)
            {
                held = 0;
                otherKeys.Clear();
                dirty = false;
                firstTapUpAtMs = -1;
                blockedUntil = 0;
            }
        }

        public void OnMouseActivity()
        {
            lock (gate)
            {
                firstTapUpAtMs = -1;
                if (held != 0) dirty = true;
            }
        }

        public bool OnKey(int vk, bool isDown, long nowMs, int intervalMs)
        {
            int bit = vk == 0xA2 ? 1 : vk == 0xA3 ? 2 : vk == 0x11 ? 4 : 0;
            lock (gate)
            {
                if (bit == 0)
                {
                    if (isDown) otherKeys.Add(vk);
                    else otherKeys.Remove(vk);
                    firstTapUpAtMs = -1;
                    if (held != 0) dirty = true;
                    return false;
                }
                if (isDown)
                {
                    if ((held & bit) != 0) return false;
                    dirty = held != 0 || otherKeys.Count != 0 || nowMs < blockedUntil;
                    held |= bit;
                    downAt = nowMs;
                    return false;
                }
                if ((held & bit) == 0) return false;
                held &= ~bit;
                if (dirty || nowMs < downAt || nowMs - downAt > 350)
                {
                    firstTapUpAtMs = -1;
                    return false;
                }
                if (firstTapUpAtMs >= 0 && nowMs >= firstTapUpAtMs && nowMs - firstTapUpAtMs <= intervalMs)
                {
                    firstTapUpAtMs = -1;
                    blockedUntil = nowMs + 250;
                    return true;
                }
                firstTapUpAtMs = nowMs;
                return false;
            }
        }
    }
}
