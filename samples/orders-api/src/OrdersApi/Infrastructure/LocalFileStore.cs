using OrdersApi.Abstractions;

namespace OrdersApi.Infrastructure;

public class LocalFileStore(string folder) : IFileStore
{
    public async Task SaveAsync(string name, string content)
    {
        Directory.CreateDirectory(folder);
        await File.WriteAllTextAsync(Path.Combine(folder, Path.GetFileName(name)), content);
    }
}
