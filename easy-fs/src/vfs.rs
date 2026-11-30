use super::{
    block_cache_sync_all, get_block_cache, BlockDevice, DirEntry, DiskInode, DiskInodeType,
    EasyFileSystem, DIRENT_SZ,
};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use spin::{Mutex, MutexGuard};
/// Virtual filesystem layer over easy-fs
pub struct Inode {
    block_id: usize,
    block_offset: usize,
    fs: Arc<Mutex<EasyFileSystem>>,
    block_device: Arc<dyn BlockDevice>,
}

impl Inode {
    /// Create a vfs inode
    pub fn new(
        block_id: u32,
        block_offset: usize,
        fs: Arc<Mutex<EasyFileSystem>>,
        block_device: Arc<dyn BlockDevice>,
    ) -> Self {
        Self {
            block_id: block_id as usize,
            block_offset,
            fs,
            block_device,
        }
    }
    /// Call a function over a disk inode to read it
    fn read_disk_inode<V>(&self, f: impl FnOnce(&DiskInode) -> V) -> V {
        get_block_cache(self.block_id, Arc::clone(&self.block_device))
            .lock()
            .read(self.block_offset, f)
    }
    /// Call a function over a disk inode to modify it
    fn modify_disk_inode<V>(&self, f: impl FnOnce(&mut DiskInode) -> V) -> V {
        get_block_cache(self.block_id, Arc::clone(&self.block_device))
            .lock()
            .modify(self.block_offset, f)
    }
    fn entries<'a>(
        &'a self,
        directory: &'a DiskInode,
    ) -> impl Iterator<Item = (usize, DirEntry)> + 'a {
        assert!(directory.is_dir());
        (0..directory.size as usize / DIRENT_SZ).map(move |index| {
            let offset = index * DIRENT_SZ;
            let mut entry = DirEntry::empty();
            assert_eq!(
                directory.read_at(offset, entry.as_bytes_mut(), &self.block_device),
                DIRENT_SZ
            );
            (offset, entry)
        })
    }

    fn find_inode_id(&self, name: &str, directory: &DiskInode) -> Option<u32> {
        self.entries(directory).find_map(|(_, entry)| {
            (!entry.name().is_empty() && entry.name() == name).then_some(entry.inode_id() as u32)
        })
    }

    fn valid_name(name: &str) -> bool {
        !name.is_empty() && name.len() <= crate::layout::NAME_LENGTH_LIMIT && !name.contains('/')
    }

    fn insert_entry(
        &self,
        fs: &mut MutexGuard<EasyFileSystem>,
        directory: &mut DiskInode,
        name: &str,
        id: u32,
    ) {
        let free_offset = self
            .entries(directory)
            .find(|(_, entry)| entry.name().is_empty())
            .map(|(offset, _)| offset);
        let offset = free_offset.unwrap_or(directory.size as usize);
        if free_offset.is_none() {
            self.increase_size((offset + DIRENT_SZ) as u32, directory, fs);
        }
        directory.write_at(
            offset,
            DirEntry::new(name, id).as_bytes(),
            &self.block_device,
        );
    }

    /// Return the stable index of this inode on disk.
    pub fn id(&self) -> u32 {
        self.fs.lock().inode_id(self.block_id, self.block_offset)
    }

    /// Count live directory entries that point to this inode.
    pub fn link_count(&self, id: u32) -> u32 {
        let _fs = self.fs.lock();
        self.read_disk_inode(|directory| {
            self.entries(directory)
                .filter(|(_, entry)| !entry.name().is_empty() && entry.inode_id() as u32 == id)
                .count() as u32
        })
    }

    /// Add a directory entry pointing to the old name's inode.
    pub fn link(&self, old: &str, new: &str) -> Option<()> {
        if !Self::valid_name(new) {
            return None;
        }
        let mut fs = self.fs.lock();
        self.modify_disk_inode(|directory| {
            let id = self.find_inode_id(old, directory)?;
            if self.find_inode_id(new, directory).is_some() {
                return None;
            }
            self.insert_entry(&mut fs, directory, new, id);
            Some(())
        })?;
        block_cache_sync_all();
        Some(())
    }

    /// Remove a name and return the inode so its owner can manage reclamation.
    pub fn unlink(&self, name: &str) -> Option<Inode> {
        let fs = self.fs.lock();
        let id = self.modify_disk_inode(|directory| {
            let (offset, entry) = self
                .entries(directory)
                .find(|(_, entry)| !entry.name().is_empty() && entry.name() == name)?;
            directory.write_at(offset, DirEntry::empty().as_bytes(), &self.block_device);
            Some(entry.inode_id() as u32)
        })?;
        let (block, offset) = fs.get_disk_inode_pos(id);
        block_cache_sync_all();
        Some(Self::new(
            block,
            offset,
            self.fs.clone(),
            self.block_device.clone(),
        ))
    }

    /// Reclaim an inode after its final directory entry and open file disappear.
    pub fn reclaim(&self) {
        self.clear();
        let mut fs = self.fs.lock();
        let id = fs.inode_id(self.block_id, self.block_offset);
        fs.dealloc_inode(id);
        block_cache_sync_all();
    }

    /// Find inode under current inode by name
    pub fn find(&self, name: &str) -> Option<Arc<Inode>> {
        let fs = self.fs.lock();
        self.read_disk_inode(|disk_inode| {
            self.find_inode_id(name, disk_inode).map(|inode_id| {
                let (block_id, block_offset) = fs.get_disk_inode_pos(inode_id);
                Arc::new(Self::new(
                    block_id,
                    block_offset,
                    self.fs.clone(),
                    self.block_device.clone(),
                ))
            })
        })
    }
    /// Increase the size of a disk inode
    fn increase_size(
        &self,
        new_size: u32,
        disk_inode: &mut DiskInode,
        fs: &mut MutexGuard<EasyFileSystem>,
    ) {
        if new_size < disk_inode.size {
            return;
        }
        let blocks_needed = disk_inode.blocks_num_needed(new_size);
        let mut v: Vec<u32> = Vec::new();
        for _ in 0..blocks_needed {
            v.push(fs.alloc_data());
        }
        disk_inode.increase_size(new_size, v, &self.block_device);
    }
    /// Create inode under current inode by name
    pub fn create(&self, name: &str) -> Option<Arc<Inode>> {
        if !Self::valid_name(name) {
            return None;
        }
        let mut fs = self.fs.lock();
        let op = |root_inode: &DiskInode| {
            // assert it is a directory
            assert!(root_inode.is_dir());
            // has the file been created?
            self.find_inode_id(name, root_inode)
        };
        if self.read_disk_inode(op).is_some() {
            return None;
        }
        // create a new file
        // alloc a inode with an indirect block
        let new_inode_id = fs.alloc_inode();
        // initialize inode
        let (new_inode_block_id, new_inode_block_offset) = fs.get_disk_inode_pos(new_inode_id);
        get_block_cache(new_inode_block_id as usize, Arc::clone(&self.block_device))
            .lock()
            .modify(new_inode_block_offset, |new_inode: &mut DiskInode| {
                new_inode.initialize(DiskInodeType::File);
            });
        self.modify_disk_inode(|root_inode| {
            self.insert_entry(&mut fs, root_inode, name, new_inode_id);
        });

        let (block_id, block_offset) = fs.get_disk_inode_pos(new_inode_id);
        block_cache_sync_all();
        // return inode
        Some(Arc::new(Self::new(
            block_id,
            block_offset,
            self.fs.clone(),
            self.block_device.clone(),
        )))
        // release efs lock automatically by compiler
    }
    /// List inodes under current inode
    pub fn ls(&self) -> Vec<String> {
        let _fs = self.fs.lock();
        self.read_disk_inode(|disk_inode| {
            self.entries(disk_inode)
                .filter(|(_, entry)| !entry.name().is_empty())
                .map(|(_, entry)| String::from(entry.name()))
                .collect()
        })
    }
    /// Read data from current inode
    pub fn read_at(&self, offset: usize, buf: &mut [u8]) -> usize {
        let _fs = self.fs.lock();
        self.read_disk_inode(|disk_inode| disk_inode.read_at(offset, buf, &self.block_device))
    }
    /// Write data to current inode
    pub fn write_at(&self, offset: usize, buf: &[u8]) -> usize {
        let mut fs = self.fs.lock();
        let size = self.modify_disk_inode(|disk_inode| {
            self.increase_size((offset + buf.len()) as u32, disk_inode, &mut fs);
            disk_inode.write_at(offset, buf, &self.block_device)
        });
        block_cache_sync_all();
        size
    }
    /// Clear the data in current inode
    pub fn clear(&self) {
        let mut fs = self.fs.lock();
        self.modify_disk_inode(|disk_inode| {
            let size = disk_inode.size;
            let data_blocks_dealloc = disk_inode.clear_size(&self.block_device);
            assert!(data_blocks_dealloc.len() == DiskInode::total_blocks(size) as usize);
            for data_block in data_blocks_dealloc.into_iter() {
                fs.dealloc_data(data_block);
            }
        });
        block_cache_sync_all();
    }
}
