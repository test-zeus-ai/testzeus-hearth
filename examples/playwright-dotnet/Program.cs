// Connects to a Hearth farm, opens a page and prints its title. `dotnet run [engine]`.
using Microsoft.Playwright;

var url = (Environment.GetEnvironmentVariable("HEARTH_URL") ?? "http://localhost:8080").TrimEnd('/');
var key = Environment.GetEnvironmentVariable("HEARTH_KEY")
    ?? throw new InvalidOperationException("set HEARTH_KEY to a team's API key (`hearth key`)");
var engine = args.Length > 0 ? args[0] : "chromium";
var ws = "ws" + url["http".Length..];

using var playwright = await Playwright.CreateAsync();
var type = engine switch
{
    "firefox" => playwright.Firefox,
    "webkit" => playwright.Webkit,
    _ => playwright.Chromium,
};

await using var browser = await type.ConnectAsync($"{ws}/playwright/{type.Name}", new BrowserTypeConnectOptions
{
    Headers = new Dictionary<string, string> { ["Authorization"] = $"Bearer {key}" },
    Timeout = 180_000,
});

var context = await browser.NewContextAsync(new BrowserNewContextOptions { Locale = "en-GB" });
var page = await context.NewPageAsync();
await page.GotoAsync("https://example.com");
Console.WriteLine($"{type.Name}: {await page.TitleAsync()}");
