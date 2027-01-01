// The memory scenarios for .NET Framework: the same plants as sample/Mem.cs, in C# 5 and without calls that only modern .NET has.
// Compiled together with Win.cs by the Framework's own csc.exe on the runner.
using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.CompilerServices;
using System.Threading;

public class Slot { public long X; }
public class Small { public int A, B; public Small(int a) { A = a; } }
public class Gen<T> { public T V; }
public class ByA { public long X; }
public class ByB { public long X; public long Y; }
public class ThreadObj { public long X; }
public class Tracked { public long X; public Tracked(long x) { X = x; } }
public class Churn { public long X; }
public class StaticLeak { public long X; }
public class EventSub { public long X; public void OnTick() { X++; } }
public class CacheEntry { public long X; }
public class BoundedEntry { public long X; }
public class TimerHolder { public long X; }

public static class Leaks
{
    public static List<StaticLeak> Static = new List<StaticLeak>();
    public static event Action Tick;
    public static Dictionary<int, CacheEntry> Cache = new Dictionary<int, CacheEntry>();
    public static Dictionary<int, BoundedEntry> Bounded = new Dictionary<int, BoundedEntry>();
    public static List<Timer> Timers = new List<Timer>();
    public static List<Churn> Held = new List<Churn>(); // only filled by the control that makes the harmless types leak
    static int nextKey, nextBounded, boundedOldest;

    public static void Raise() { Action t = Tick; if (t != null) t(); }

    [MethodImpl(MethodImplOptions.NoInlining)] public static void Round(int leakScale, int churn, bool hold)
    {
        for (int i = 0; i < 1000 * leakScale; i++) Static.Add(new StaticLeak());
        for (int i = 0; i < 500 * leakScale; i++) Tick += new EventSub().OnTick;
        for (int i = 0; i < 300 * leakScale; i++) Cache[nextKey++] = new CacheEntry();
        for (int i = 0; i < 50 * leakScale; i++) { TimerHolder h = new TimerHolder(); Timers.Add(new Timer(delegate(object o) { }, h, 3600000, 3600000)); }
        Churn[] keep = new Churn[100];
        for (int i = 0; i < churn; i++) { Churn c = new Churn(); keep[i % 100] = c; if (hold) Held.Add(c); }
        for (int i = 0; i < 500; i++) { Bounded[nextBounded++] = new BoundedEntry(); if (!hold && Bounded.Count > 2000) Bounded.Remove(boundedOldest++); }
    }
}

public static class MemScenarios
{
    public static object Sink;

    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeSmall(int n) { for (int i = 0; i < n; i++) Sink = new Small(i); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeSmallArrays(int n) { for (int i = 0; i < n; i++) Sink = new Slot[8]; }
    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeStrings(int n) { for (int i = 0; i < n; i++) Sink = new string('x', 10); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeGenInt(int n) { for (int i = 0; i < n; i++) Sink = new Gen<int>(); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeGenStr(int n) { for (int i = 0; i < n; i++) Sink = new Gen<string>(); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeLoh(int n) { for (int i = 0; i < n; i++) Sink = new long[12500]; }
    [MethodImpl(MethodImplOptions.NoInlining)] static void AllocA(int n) { for (int i = 0; i < n; i++) Sink = new ByA(); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void AllocB(int n) { for (int i = 0; i < n; i++) Sink = new ByB(); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void ThreadWork(int n) { for (int i = 0; i < n; i++) Sink = new ThreadObj(); }

    /// Asks the profiler for a heap picture (a forced full collection) and waits until the profiler has removed the request.
    static void Snapshot(string label, string types)
    {
        string o = Environment.GetEnvironmentVariable("PROF_OUT"), mem = Environment.GetEnvironmentVariable("PROF_MEM");
        if (string.IsNullOrEmpty(o) || mem == null || !mem.Contains("heap")) return;
        File.WriteAllText(o + ".heap", label + "|" + types + "\n");
        DateTime end = DateTime.UtcNow.AddSeconds(60);
        while (File.Exists(o + ".heap")) { if (DateTime.UtcNow > end) throw new TimeoutException("the profiler did not answer the request for a heap picture"); Thread.Sleep(1); }
    }

    public static bool Run(string sc, long n)
    {
        if (sc == "alloc")
        {
            MakeSmall(100000); MakeSmallArrays(10000); MakeStrings(5000); MakeGenInt(20000); MakeGenStr(10000); MakeLoh(20); AllocA(1000); AllocB(2000);
            Thread[] ts = new Thread[4];
            for (int k = 0; k < ts.Length; k++) { ts[k] = new Thread(delegate() { ThreadWork(25000); }); ts[k].Start(); }
            foreach (Thread t in ts) t.Join();
        }
        else if (sc == "live")
        {
            List<Small> small = new List<Small>(); for (int i = 0; i < 50000; i++) small.Add(new Small(i));
            List<Slot[]> arrs = new List<Slot[]>(); for (int i = 0; i < 1000; i++) arrs.Add(new Slot[8]);
            List<Gen<int>> gi = new List<Gen<int>>(); for (int i = 0; i < 10000; i++) gi.Add(new Gen<int>());
            List<Gen<string>> gs = new List<Gen<string>>(); for (int i = 0; i < 5000; i++) gs.Add(new Gen<string>());
            List<long[]> loh = new List<long[]>(); for (int i = 0; i < 20; i++) loh.Add(new long[12500]);
            MakeSmall(100000); // garbage; the last one stays in Sink
            if (n == 1) { small = null; arrs = null; gi = null; gs = null; loh = null; } // control: drop everything before the picture
            Snapshot("live", "");
            GC.KeepAlive(small); GC.KeepAlive(arrs); GC.KeepAlive(gi); GC.KeepAlive(gs); GC.KeepAlive(loh);
        }
        else if (sc == "memtime")
        {   // truth: 8 arrays of 3,000,024 B stay on the large object heap
            List<byte[]> big = new List<byte[]>();
            for (int r = 0; r < 8; r++) { MakeSmall(200000); big.Add(new byte[3000000]); }
            GC.Collect(2, GCCollectionMode.Forced);
            Console.WriteLine("RESULT mem label=final count0=" + GC.CollectionCount(0));
            GC.KeepAlive(big);
        }
        else if (sc == "leaks")
        {
            bool hold = n == 3; int scale = hold ? 1 : n >= 1000 ? 0 : (int)n;
            for (int r = 1; r <= 12; r++)
            {
                Leaks.Round(scale, 10000, hold);
                GC.Collect();
                Snapshot("round" + r, r == 12 ? "StaticLeak,EventSub,CacheEntry,TimerHolder,Churn" : "");
            }
        }
        else if (sc == "track")
        {
            List<Tracked> keep = new List<Tracked>();
            for (int i = 0; i < 100000; i++)
            {
                Tracked t = new Tracked(i);
                if (i % 10 == 0) keep.Add(t);
                if (i % 5000 == 0) GC.Collect(0);
                if (i % 20000 == 0) GC.Collect(1);
                Sink = new Small(i); Sink = new byte[64]; // garbage between the survivors, so that a compaction moves them
            }
            Snapshot("track", "");
            GC.KeepAlive(keep);
        }
        else return false;
        return true;
    }
}
