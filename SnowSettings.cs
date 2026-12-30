using System.ComponentModel;
using System.IO;
using System.Runtime.CompilerServices;
using System.Text.Json;

namespace WinSnowRoll;

/// <summary>Settings shared by the overlay and the settings window.</summary>
public sealed class SnowSettings : INotifyPropertyChanged
{
    private double _flakeAmount = 140;
    private double _fallSpeed = 75;
    private double _flakeSize = 3;
    private bool _windEnabled = true;
    private double _windStrength = 25;
    private double _maxPileHeight = 32;
    private double _buildUpSpeed = 1.2;
    private double _snowballGrowthRate = 1;
    private double _maxSnowballSize = 28;

    public double FlakeAmount
    {
        get => _flakeAmount;
        set => SetField(ref _flakeAmount, value);
    }

    public double FallSpeed
    {
        get => _fallSpeed;
        set => SetField(ref _fallSpeed, value);
    }

    public double FlakeSize
    {
        get => _flakeSize;
        set => SetField(ref _flakeSize, value);
    }

    public bool WindEnabled
    {
        get => _windEnabled;
        set => SetField(ref _windEnabled, value);
    }

    public double WindStrength
    {
        get => _windStrength;
        set => SetField(ref _windStrength, value);
    }

    public double MaxPileHeight
    {
        get => _maxPileHeight;
        set => SetField(ref _maxPileHeight, value);
    }

    public double BuildUpSpeed
    {
        get => _buildUpSpeed;
        set => SetField(ref _buildUpSpeed, value);
    }

    public double SnowballGrowthRate
    {
        get => _snowballGrowthRate;
        set => SetField(ref _snowballGrowthRate, value);
    }

    public double MaxSnowballSize
    {
        get => _maxSnowballSize;
        set => SetField(ref _maxSnowballSize, value);
    }

    public event PropertyChangedEventHandler? PropertyChanged;

    private void SetField<T>(ref T field, T value, [CallerMemberName] string? name = null)
    {
        if (EqualityComparer<T>.Default.Equals(field, value))
            return;

        field = value;
        OnPropertyChanged(name);
    }

    private void OnPropertyChanged([CallerMemberName] string? name = null) =>
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));

    public void Randomize(Random random)
    {
        _flakeAmount = random.Next(60, 261);
        _fallSpeed = random.Next(35, 151);
        _flakeSize = random.Next(2, 7);
        _windEnabled = random.Next(2) == 0;
        _windStrength = random.Next(5, 81);
        _maxPileHeight = random.Next(15, 61);
        _buildUpSpeed = Math.Round(random.Next(4, 31) / 10.0, 1);
        _snowballGrowthRate = Math.Round(random.Next(3, 26) / 10.0, 1);
        _maxSnowballSize = random.Next(16, 51);

        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(string.Empty));
    }

    private static string SettingsPath { get; } = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "WinSnowRoll",
        "settings.json");

    /// <summary>The persisted settings, or null when there are none or the file is unreadable.</summary>
    public static SnowSettings? Load()
    {
        try
        {
            return File.Exists(SettingsPath)
                ? JsonSerializer.Deserialize<SnowSettings>(File.ReadAllText(SettingsPath))
                : null;
        }
        catch (Exception ex) when (ex is IOException or JsonException)
        {
            return null;
        }
    }

    public void Save()
    {
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(SettingsPath)!);
            File.WriteAllText(SettingsPath, JsonSerializer.Serialize(this, new JsonSerializerOptions { WriteIndented = true }));
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
        }
    }
}
