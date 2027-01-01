// Objects with planted numbers; tests/it/memory.rs holds them, written down by hand. C# 5, like Calls.cs.
using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Reflection.Emit;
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

// Each type below is held in one way only, so the field that the library names is known.
public class InField { public long X; }
public class InBase { public long X; }
public class InList { public long X; }
public class Base { public InBase OfBase = new InBase(); }
public class Holder : Base { public int N = 7; public InField Second = new InField(); public InList[] Items = new InList[3]; }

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

    [MethodImpl(MethodImplOptions.NoInlining)] public static void Round(int scale, int churn, bool hold)
    {
        for (int i = 0; i < 1000 * scale; i++) Static.Add(new StaticLeak());
        for (int i = 0; i < 500 * scale; i++) Tick += new EventSub().OnTick;
        for (int i = 0; i < 300 * scale; i++) Cache[nextKey++] = new CacheEntry();
        for (int i = 0; i < 50 * scale; i++) { TimerHolder h = new TimerHolder(); Timers.Add(new Timer(delegate(object o) { }, h, 3600000, 3600000)); }
        Churn[] keep = new Churn[100];
        for (int i = 0; i < churn; i++) { Churn c = new Churn(); keep[i % 100] = c; if (hold) Held.Add(c); }
        for (int i = 0; i < 500; i++) { Bounded[nextBounded++] = new BoundedEntry(); if (!hold && Bounded.Count > 2000) Bounded.Remove(boundedOldest++); }
    }
}

public static class Memory
{
    public static object Sink;
    public static Holder Kept;
    public static WeakReference Watch;

    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeSmall(int n) { for (int i = 0; i < n; i++) Sink = new Small(i); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeSmallArrays(int n) { for (int i = 0; i < n; i++) Sink = new Slot[8]; }
    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeStrings(int n) { for (int i = 0; i < n; i++) Sink = new string('x', 10); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeGenInt(int n) { for (int i = 0; i < n; i++) Sink = new Gen<int>(); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeGenStr(int n) { for (int i = 0; i < n; i++) Sink = new Gen<string>(); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeLoh(int n) { for (int i = 0; i < n; i++) Sink = new long[12500]; }
    [MethodImpl(MethodImplOptions.NoInlining)] static void AllocA(int n) { for (int i = 0; i < n; i++) Sink = new ByA(); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void AllocB(int n) { for (int i = 0; i < n; i++) Sink = new ByB(); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void ThreadWork(int n) { for (int i = 0; i < n; i++) Sink = new ThreadObj(); }

    // A weak reference looks at one of them too. It is the shortest way there, and it holds nothing.
    // In a method of its own: once it has ended, nothing on the stack holds its objects any more.
    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeHolder() { Kept = new Holder(); Kept.Items[2] = new InList(); Watch = new WeakReference(Kept.Second); }

    /// Asks the library for a picture, as Debrief does, and waits until the library has removed the request.
    static void Picture(string label, params string[] types)
    {
        string results = Environment.GetEnvironmentVariable("DEBRIEF_EXACT_OUT"), memory = Environment.GetEnvironmentVariable("DEBRIEF_EXACT_MEMORY");
        if (string.IsNullOrEmpty(results) || memory == null || !memory.Contains("pictures")) return;
        string request = results + ".picture", text = label + "\n";
        foreach (string t in types) text += t + "\n";
        File.WriteAllText(request, text + "end\n");
        DateTime end = DateTime.UtcNow.AddSeconds(120);
        while (File.Exists(request)) { if (DateTime.UtcNow > end) throw new TimeoutException("the library did not answer the request for a picture"); Thread.Sleep(1); }
    }

    /// A type of its own in a module of its own that .NET unloads when nobody uses it any more: "Plug7" with 7 objects and 14 calls of Hit.
    [MethodImpl(MethodImplOptions.NoInlining)] static void Plug(int i)
    {
        AssemblyBuilder a = AssemblyBuilder.DefineDynamicAssembly(new AssemblyName("Plug" + i), AssemblyBuilderAccess.RunAndCollect);
        TypeBuilder t = a.DefineDynamicModule("Plug" + i).DefineType("Plug" + i, TypeAttributes.Public);
        t.DefineDefaultConstructor(MethodAttributes.Public);
        t.DefineMethod("Hit", MethodAttributes.Public | MethodAttributes.Static, typeof(void), new Type[0]).GetILGenerator().Emit(OpCodes.Ret);
        Type made = t.CreateType();
        for (int k = 0; k < i; k++) Sink = Activator.CreateInstance(made);
        Action hit = (Action)Delegate.CreateDelegate(typeof(Action), made.GetMethod("Hit"));
        for (int k = 0; k < 2 * i; k++) hit();
        Sink = null;
    }

    /// What modern .NET itself says about its last collection: its number, and the bytes of each generation after it. .NET Framework can't say it.
    static string OwnNumbers()
    {
        MethodInfo ask = typeof(GC).GetMethod("GetGCMemoryInfo", new Type[0]);
        if (ask == null) return "none";
        object info = ask.Invoke(null, null);
        Type t = info.GetType();
        // The generations come as a span, which only code can read, not reflection: so a few lines of code are made here.
        MethodInfo all = t.GetProperty("GenerationInfo").GetGetMethod(), one = all.ReturnType.GetMethod("get_Item");
        Type g = one.ReturnType.GetElementType().IsGenericParameter ? all.ReturnType.GetGenericArguments()[0] : one.ReturnType.GetElementType();
        DynamicMethod size = new DynamicMethod("size", typeof(long), new Type[] { typeof(object), typeof(int) }, typeof(Memory).Module, true);
        ILGenerator il = size.GetILGenerator();
        LocalBuilder span = il.DeclareLocal(all.ReturnType);
        il.Emit(OpCodes.Ldarg_0); il.Emit(OpCodes.Unbox, t); il.Emit(OpCodes.Call, all); il.Emit(OpCodes.Stloc, span);
        il.Emit(OpCodes.Ldloca, span); il.Emit(OpCodes.Ldarg_1); il.Emit(OpCodes.Call, one);
        il.Emit(OpCodes.Call, g.GetProperty("SizeAfterBytes").GetGetMethod()); il.Emit(OpCodes.Ret);
        Func<object, int, long> read = (Func<object, int, long>)size.CreateDelegate(typeof(Func<object, int, long>));
        string text = t.GetProperty("Index").GetValue(info, null).ToString();
        for (int i = 0; i < 5; i++) text += " " + read(info, i);
        return text;
    }

    public static bool Run(string what, long n)
    {
        switch (what)
        {
            case "alloc":
            {
                MakeSmall(100000); MakeSmallArrays(10000); MakeStrings(5000); MakeGenInt(20000); MakeGenStr(10000); MakeLoh(20); AllocA(1000); AllocB(2000);
                Thread[] ts = new Thread[4];
                for (int k = 0; k < ts.Length; k++) { ts[k] = new Thread(delegate() { ThreadWork(25000); }); ts[k].Start(); }
                foreach (Thread t in ts) t.Join();
                break;
            }
            case "live": // n = 1: everything is let go before the picture
            {
                List<Small> small = new List<Small>(); for (int i = 0; i < 50000; i++) small.Add(new Small(i));
                List<Slot[]> arrays = new List<Slot[]>(); for (int i = 0; i < 1000; i++) arrays.Add(new Slot[8]);
                List<Gen<int>> gi = new List<Gen<int>>(); for (int i = 0; i < 10000; i++) gi.Add(new Gen<int>());
                List<Gen<string>> gs = new List<Gen<string>>(); for (int i = 0; i < 5000; i++) gs.Add(new Gen<string>());
                List<long[]> large = new List<long[]>(); for (int i = 0; i < 20; i++) large.Add(new long[12500]);
                MakeSmall(100000); // rubbish; the last one stays in Sink
                if (n == 1) { small = null; arrays = null; gi = null; gs = null; large = null; }
                Picture("live");
                GC.KeepAlive(small); GC.KeepAlive(arrays); GC.KeepAlive(gi); GC.KeepAlive(gs); GC.KeepAlive(large);
                break;
            }
            case "collections": // 8 arrays of 3,000,000 bytes stay among the large objects
            {
                List<byte[]> large = new List<byte[]>();
                for (int r = 0; r < 8; r++) { MakeSmall(200000); large.Add(new byte[3000000]); }
                GC.Collect(2, GCCollectionMode.Forced);
                int count = GC.CollectionCount(0);
                Console.WriteLine("collections " + count + "\nown " + OwnNumbers());
                GC.KeepAlive(large);
                break;
            }
            case "leaks": // n = 1: as planted; 0: nothing leaks; 2: twice as much; 3: the harmless types leak too
            {
                bool hold = n == 3;
                for (int r = 1; r <= 12; r++)
                {
                    Leaks.Round(hold ? 1 : (int)n, 10000, hold);
                    GC.Collect();
                    if (r == 12) Picture("round" + r, "StaticLeak", "EventSub", "CacheEntry", "TimerHolder", "Churn"); else Picture("round" + r);
                }
                Leaks.Raise();
                break;
            }
            case "fields": // n = 1: nothing is held
                MakeHolder();
                if (n == 1) Kept = null;
                Picture("fields", "InField", "InBase", "InList");
                break;
            case "plugins": // n modules, one after the other, each unloaded before the next but one comes
                for (int i = 1; i <= n; i++)
                {
                    Plug(i);
                    for (int k = 0; k < 3; k++) { GC.Collect(); GC.WaitForPendingFinalizers(); }
                }
                break;
            case "follow": // 100,000 made, every tenth kept: 10,000
            {
                List<Tracked> keep = new List<Tracked>();
                for (int i = 0; i < 100000; i++)
                {
                    Tracked t = new Tracked(i);
                    if (i % 10 == 0) keep.Add(t);
                    if (i % 5000 == 0) GC.Collect(0);
                    if (i % 20000 == 0) GC.Collect(1);
                    Sink = new Small(i); Sink = new byte[64]; // rubbish between the survivors, so that .NET moves them together
                }
                Picture("follow");
                GC.KeepAlive(keep);
                break;
            }
            default: return false;
        }
        return true;
    }
}
