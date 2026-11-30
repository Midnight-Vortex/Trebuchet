using TrebuchetLib.ModApi;

namespace Trebuchet.ViewModels.SettingFields;

/// <summary>The key of the Mod API for a <see cref="SecretField"/>: write-only, never from the environment.</summary>
public sealed class ModApiKeySecretStore(ModApiKeyStore store) : ISecretStore
{
    public bool HasSecret => store.HasKey;

    public bool FromEnvironment => false;

    public bool CanSave => store.CanSave;

    public void Save(string secret) => store.Save(secret);

    public void Delete() => store.Delete();
}
