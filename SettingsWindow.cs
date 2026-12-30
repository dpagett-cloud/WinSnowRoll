using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Data;

namespace WinSnowRoll;

/// <summary>
/// Settings sliders and actions. The layout is created in code (no XAML) so the project
/// compiles with a plain C# compiler — see build.cmd.
/// </summary>
public class SettingsWindow : Window
{
    private readonly SnowSettings _settings;
    private readonly SnowEngine _engine;

    public SettingsWindow(SnowSettings settings, SnowEngine engine)
    {
        Title = "WinSnowRoll Settings";
        Icon = AppIcon.CreateWpf(32);
        Width = 430;
        Height = 650;
        WindowStartupLocation = WindowStartupLocation.CenterScreen;
        Topmost = true;
        ShowInTaskbar = true;

        _settings = settings;
        _engine = engine;
        DataContext = _settings;

        var panel = new StackPanel { Margin = new Thickness(16) };

        panel.Children.Add(Heading("Falling snow"));
        panel.Children.Add(Caption("Flake intensity (amount)"));
        panel.Children.Add(BoundSlider("FlakeAmount", 20, 600));
        panel.Children.Add(Caption("Fall speed"));
        panel.Children.Add(BoundSlider("FallSpeed", 20, 250));
        panel.Children.Add(Caption("Flake size"));
        panel.Children.Add(BoundSlider("FlakeSize", 1, 10));

        panel.Children.Add(Divider());
        panel.Children.Add(Heading("Wind"));
        var wind = new CheckBox { Content = "Random wind", Margin = new Thickness(0, 12, 0, 4) };
        wind.SetBinding(ToggleButton.IsCheckedProperty, TwoWay("WindEnabled"));
        panel.Children.Add(wind);
        panel.Children.Add(Caption("Wind strength"));
        panel.Children.Add(BoundSlider("WindStrength", 0, 150));

        panel.Children.Add(Divider());
        panel.Children.Add(Heading("Settled snow and snowballs"));
        panel.Children.Add(Caption("Maximum snow depth"));
        panel.Children.Add(BoundSlider("MaxPileHeight", 5, 100));
        panel.Children.Add(Caption("Build-up speed"));
        panel.Children.Add(BoundSlider("BuildUpSpeed", 0.1, 5));
        panel.Children.Add(Caption("Snowball growth rate"));
        panel.Children.Add(BoundSlider("SnowballGrowthRate", 0.1, 5));
        panel.Children.Add(Caption("Maximum snowball size"));
        panel.Children.Add(BoundSlider("MaxSnowballSize", 10, 80));

        panel.Children.Add(Divider());
        var buttons = new StackPanel { Orientation = Orientation.Horizontal };
        buttons.Children.Add(Action("Fill now", FillNow_Click, new Thickness(0, 0, 8, 0)));
        buttons.Children.Add(Action("Clear all", ClearAll_Click, new Thickness(0, 0, 8, 0)));
        buttons.Children.Add(Action("Randomize settings", Randomize_Click, new Thickness(0)));
        panel.Children.Add(buttons);

        Content = new ScrollViewer
        {
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
            Content = panel
        };
    }

    private void FillNow_Click(object sender, RoutedEventArgs e) => _engine.FillNow();

    private void ClearAll_Click(object sender, RoutedEventArgs e) => _engine.ClearAll();

    private void Randomize_Click(object sender, RoutedEventArgs e)
    {
        _settings.Randomize(new Random());
        // Refresh all bindings after the bulk settings change.
        DataContext = null;
        DataContext = _settings;
    }

    private static TextBlock Heading(string text) =>
        new() { Text = text, FontWeight = FontWeights.Bold, FontSize = 16 };

    private static TextBlock Caption(string text) =>
        new() { Text = text, Margin = new Thickness(0, 12, 0, 4) };

    private static Separator Divider() => new() { Margin = new Thickness(0, 16, 0, 16) };

    private static Binding TwoWay(string path) => new(path) { Mode = BindingMode.TwoWay };

    private static Slider BoundSlider(string path, double minimum, double maximum)
    {
        var slider = new Slider { Minimum = minimum, Maximum = maximum };
        slider.SetBinding(RangeBase.ValueProperty, TwoWay(path));
        return slider;
    }

    private static Button Action(string text, RoutedEventHandler onClick, Thickness margin)
    {
        var button = new Button
        {
            Content = text,
            Margin = margin,
            Padding = new Thickness(12, 6, 12, 6)
        };
        button.Click += onClick;
        return button;
    }
}
